//! The rows of a job's map as a player sees them, for whoever reviews them.

use moru_core::world::look::RowLook;
use moru_runtime::looks::{Draft, MapLooks};

use crate::{Workbench, blocking, lock};

/// The map that was looked at last, by its job: reading one takes too long
/// for every key that is pressed.
pub(crate) type Kept = std::sync::Mutex<Option<(String, MapLooks)>>;

impl Workbench {
    /// How the row `key` of `file` looks in the map of the job, before and
    /// with its translation. `texts` are those the person hasn't saved.
    pub async fn map_look(
        &self,
        id: String,
        file: String,
        key: String,
        texts: Vec<Draft>,
    ) -> Result<RowLook, String> {
        let this = self.clone();
        blocking(move || {
            let _lease = this.lease_to_look(&id)?;
            let job = this.open_job(&id)?;
            let mut kept = lock(&this.0.looks);
            if !matches!(&*kept, Some((of, _)) if *of == id) {
                // Two maps need not be in memory at once.
                *kept = None;
                this.check_job_source(&job)?;
                *kept = Some((id, MapLooks::open(&job)?));
            }
            let (_, looks) = kept.as_mut().expect("opened just now");
            let look = looks.of(&job, &file, &key, &texts);
            if matches!(&look, Err(error) if error.starts_with("world-")) {
                *kept = None;
            }
            look
        })
        .await
    }
}
