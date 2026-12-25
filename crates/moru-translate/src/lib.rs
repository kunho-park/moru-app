//! moru's translation lane: what a pack is about ([`brief`]) and what a
//! player reads together ([`context`]), the prompts ([`prompt`]), batch
//! translation with deterministic checks and repair ([`translator`]), the run
//! itself with its waves and adaptive admission ([`lane`]), one rendering per
//! recurring label name in
//! a job ([`rules`]), the term desk that curates a job's vocabulary and
//! settles the questions its lanes raise ([`terms`]), the rows a pack update
//! keeps from the previous version's translation ([`previous`]), slow
//! mode's rounds through a provider's batch endpoint ([`slow`]), the review
//! that ends every run ([`finish`]), and the durable job record that makes
//! pause, quota stops and resume lose nothing ([`job`]). [`run`] puts them
//! together.
//!
//! The glossary and the translation memory are read through
//! [`sources::TermSource`] and [`sources::TmMemory`]; the lane never
//! writes the glossary.

mod answer;
pub mod brief;
pub mod budget;
mod caller;
pub mod context;
pub mod finish;
pub mod golden;
pub mod graph;
pub mod job;
mod json_repair;
pub mod lane;
pub mod limiter;
mod limits;
pub mod model;
pub mod pictures;
pub mod previous;
pub mod prompt;
mod result;
pub mod review;
pub mod rules;
pub mod run;
pub mod scope;
pub mod slow;
pub mod sources;
pub mod terms;
mod texts;
mod throttle;
pub mod translator;
mod warmup;

pub use brief::Brief;
pub use budget::{Budget, Meter, Metered, Preset, Role};
pub use finish::{Quality, ReviewDepth};
pub use job::{
    JobBudget, JobControl, JobDir, JobOptions, JobRecord, JobState, Pause, PauseReason, UsageTotals,
};
pub use lane::{
    EntryResult, EntryStatus, Lane, LaneConfig, LaneEvent, LaneFile, LaneOutcome, Stage, Stats,
    Stop, TransportPolicy,
};
pub use model::{MockScript, Reply, ScriptedModel, TranslationModel};
pub use result::finished_files;
pub use run::{
    Crew, JobGlossary, JobRun, PackFacts, Pictures, TermsRun, WholeRun, export, file_outputs,
    lane_files, output_config, run_job, run_job_with_terms, run_whole_job,
};
pub use scope::{LeftOut, Scope, TextKind};
pub use slow::{Item, RemoteBatches};
pub use sources::{StaticTerms, TermSource, TmMemory, glossary_version};
pub use terms::TermMessage;
