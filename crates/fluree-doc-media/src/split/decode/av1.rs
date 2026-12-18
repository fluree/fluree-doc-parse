//! AV1, through `rav1d`, the Rust port of dav1d, built without its
//! assembly (pure Rust). rav1d's interface is dav1d's C one, so it is
//! called through `unsafe` here, in this module alone, following the
//! contract its functions state: a context from `dav1d_open` used until
//! `dav1d_close`, data created by `dav1d_data_create` and released by
//! `dav1d_data_unref`, each picture from `dav1d_get_picture` released by
//! `dav1d_picture_unref` once read. The planes of a picture are read while
//! it is held, `stride × height` bytes each, as dav1d allocates them.

use super::{Decoder, MAX_PIXELS};
use crate::split::picture::{shrink, Picture};
use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{Dav1dContext, Dav1dSettings};
use rav1d::include::dav1d::headers::{
    DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420, DAV1D_PIXEL_LAYOUT_I422,
};
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings, dav1d_flush,
    dav1d_get_picture, dav1d_open, dav1d_picture_unref, dav1d_send_data,
};
use std::mem::MaybeUninit;
use std::ptr::NonNull;

/// dav1d's "try again": its errors are negative errno values.
const EAGAIN: i32 = -libc::EAGAIN;

/// The most times data is offered again while the decoder says to try
/// again: a decoder that never takes it is given up on.
const MAX_TRIES: usize = 64;

pub(crate) struct Av1 {
    ctx: Option<Dav1dContext>,
    /// The configuration OBUs (the sequence header), sent before each
    /// keyframe.
    config: Vec<u8>,
    max_side: u32,
}

fn open() -> Result<Dav1dContext, String> {
    let mut s = MaybeUninit::<Dav1dSettings>::uninit();
    // SAFETY: `s` is valid to write a `Dav1dSettings` to, which
    // `dav1d_default_settings` does whole.
    let mut s = unsafe {
        dav1d_default_settings(NonNull::new(s.as_mut_ptr()).ok_or("no settings")?);
        s.assume_init()
    };
    s.n_threads = 1;
    s.max_frame_delay = 1;
    s.apply_grain = 0;
    s.frame_size_limit = MAX_PIXELS as u32;
    let mut ctx: Option<Dav1dContext> = None;
    // SAFETY: both pointers are to live locals of the types dav1d_open
    // reads and writes.
    let r = unsafe { dav1d_open(NonNull::new(&mut ctx), NonNull::new(&mut s)) };
    if r.0 < 0 {
        return Err(format!("the AV1 decoder did not open ({})", r.0));
    }
    ctx.ok_or_else(|| "the AV1 decoder did not open".into())
}

impl Av1 {
    pub(crate) fn new(config: &[u8], max_side: u32) -> Result<Self, String> {
        Ok(Av1 {
            ctx: Some(open()?),
            config: config.to_vec(),
            max_side,
        })
    }

    /// The next picture the decoder has, read and released.
    fn picture(&mut self) -> Result<Option<Picture>, String> {
        let mut pic = Dav1dPicture::default();
        // SAFETY: the context is open; `pic` is a live picture to write to.
        let r = unsafe { dav1d_get_picture(self.ctx, NonNull::new(&mut pic)) };
        if r.0 == EAGAIN {
            return Ok(None);
        }
        if r.0 < 0 {
            return Err(format!("the AV1 decoder failed ({})", r.0));
        }
        let out = read(&pic, self.max_side);
        // SAFETY: `pic` is the picture dav1d_get_picture gave, released once.
        unsafe { dav1d_picture_unref(NonNull::new(&mut pic)) };
        out.map(Some)
    }
}

/// A picture's planes, shrunk.
fn read(pic: &Dav1dPicture, max_side: u32) -> Result<Picture, String> {
    let (w, h) = (pic.p.w.max(0) as usize, pic.p.h.max(0) as usize);
    if w == 0 || h == 0 || (w as u64) * (h as u64) > MAX_PIXELS {
        return Err(format!("an AV1 frame of {w} × {h} pixels"));
    }
    let (sx, sy, chroma) = match pic.p.layout {
        DAV1D_PIXEL_LAYOUT_I400 => (0, 0, false),
        DAV1D_PIXEL_LAYOUT_I420 => (1, 1, true),
        DAV1D_PIXEL_LAYOUT_I422 => (1, 0, true),
        _ => (0, 0, true),
    };
    let wide = pic.p.bpc > 8;
    let shift = (pic.p.bpc - 8).clamp(0, 8) as u32;
    let (ys, cs) = (pic.stride[0].max(0) as usize, pic.stride[1].max(0) as usize);
    let ch = (h + (1 << sy) - 1) >> sy;
    let plane = |i: usize, stride: usize, rows: usize| -> &[u8] {
        match pic.data[i] {
            // SAFETY: dav1d allocates each plane `stride × rows` bytes, and
            // the picture is held until this function returns.
            Some(p) if stride > 0 => unsafe {
                std::slice::from_raw_parts(p.as_ptr().cast::<u8>(), stride * rows)
            },
            _ => &[],
        }
    };
    let y = plane(0, ys, h);
    let (u, v) = if chroma {
        (plane(1, cs, ch), plane(2, cs, ch))
    } else {
        (&[][..], &[][..])
    };
    let at = |p: &[u8], stride: usize, x: usize, row: usize| -> u8 {
        if wide {
            let i = row * stride + x * 2;
            p.get(i..i + 2).map_or(128, |b| {
                (u16::from_le_bytes([b[0], b[1]]) >> shift).min(255) as u8
            })
        } else {
            p.get(row * stride + x).copied().unwrap_or(128)
        }
    };
    Ok(shrink(w as u32, h as u32, max_side, |x, yy| {
        let (cx, cy) = ((x >> sx) as usize, (yy >> sy) as usize);
        (
            at(y, ys, x as usize, yy as usize),
            at(u, cs, cx, cy),
            at(v, cs, cx, cy),
        )
    }))
}

impl Decoder for Av1 {
    fn decode(&mut self, packet: &[u8], key: bool) -> Result<Option<Picture>, String> {
        let mut bytes = Vec::with_capacity(packet.len() + self.config.len());
        if key {
            bytes.extend_from_slice(&self.config);
        }
        bytes.extend_from_slice(packet);
        let mut data = Dav1dData::default();
        // SAFETY: `data` is a live Dav1dData to write to; the buffer it gets
        // is `bytes.len()` long, and filled before it is sent.
        let buf = unsafe { dav1d_data_create(NonNull::new(&mut data), bytes.len()) };
        if buf.is_null() {
            return Err("the AV1 decoder could not take a frame".into());
        }
        // SAFETY: `buf` is `bytes.len()` bytes, fresh, not `bytes`'.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len()) };
        let mut got = None;
        let mut result = Ok(());
        for _ in 0..MAX_TRIES {
            // SAFETY: the context is open, and `data` is dav1d's.
            let r = unsafe { dav1d_send_data(self.ctx, NonNull::new(&mut data)) };
            if r.0 < 0 && r.0 != EAGAIN {
                result = Err(format!("the AV1 decoder refused a frame ({})", r.0));
                break;
            }
            match self.picture() {
                Ok(Some(p)) => got = Some(p),
                Ok(None) => {}
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
            if data.sz == 0 {
                break;
            }
        }
        // SAFETY: `data` was created by dav1d_data_create, released once.
        unsafe { dav1d_data_unref(NonNull::new(&mut data)) };
        result.map(|_| got)
    }

    fn flush(&mut self) -> Result<Option<Picture>, String> {
        self.picture()
    }

    fn reset(&mut self) -> Result<(), String> {
        // SAFETY: the context is open.
        unsafe { dav1d_flush(self.ctx.ok_or("the AV1 decoder is closed")?) };
        Ok(())
    }

    fn inter(&self) -> bool {
        true
    }
}

impl Drop for Av1 {
    fn drop(&mut self) {
        // SAFETY: the context was opened by dav1d_open and is closed once,
        // here; dav1d_close sets it to none.
        unsafe { dav1d_close(NonNull::new(&mut self.ctx)) };
    }
}
