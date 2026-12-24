//! Linux — 어디서나 믿고 부를 OS 디코더가 없다. 부르는 쪽이 FFmpeg 등으로 넘긴다.

use crate::{Error, Picture};

pub(crate) fn decode(_bytes: &[u8], _extension: &str, _raw: bool) -> Result<Picture, Error> {
    Err(Error::CannotOpen("this system has no picture decoder of its own".into()))
}
