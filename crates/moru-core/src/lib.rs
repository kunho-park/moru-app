//! moru's translation core, ported module by module from the Python engine
//! (`engine/src/moru_engine`) with golden parity: `engine/tools/golden_dump.py`
//! records v1's results in `golden/`, and [`golden::check_dir`] proves the
//! port reproduces them exactly.

pub mod batching;
pub mod golden;
pub mod placeholder;
pub mod pyre;
