//! Content-weighted palette training and spatially coherent pixel assignment.

mod encode;
mod filter;
mod histogram;
mod mapper;
mod nearest;

pub(crate) use encode::*;
pub(crate) use filter::{
    encode_data, encode_fixed_indexed, encode_fixed_indexed_libdeflate,
    final_indexed_preview_price, strip_price_indexed, strip_price_truecolor,
};
pub(crate) use histogram::{Histogram, train, train_from_histogram};
pub(crate) use mapper::{Mapper, map};
