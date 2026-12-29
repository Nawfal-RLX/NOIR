//! Thin, typed SQL helpers shared by the services. Higher level behaviour (what
//! to create, when to flag something as new) lives in the services; this layer
//! only knows how to read and write rows.

pub mod episodes;
pub mod files;
pub mod media;
pub mod roots;
