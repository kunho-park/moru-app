//! moru's translation core, ported module by module from the Python engine
//! (`engine/src/moru_engine`) with golden parity: `engine/tools/golden_dump.py`
//! records v1's results in `golden/`, and [`golden::check_dir`] proves the
//! port reproduces them exactly.

pub mod batching;
pub mod golden;
pub mod handlers;
pub mod output;
pub mod parsers;
pub mod placeholder;
pub mod pyjson;
pub mod pypath;
pub mod pyre;
pub mod pytext;
pub mod scanner;
pub mod validator;
pub mod zipfile;
