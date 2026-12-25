//! Words drawn into pictures. A model that sees reads them once, what it
//! read become rows like any other, and whoever delivers the job draws the
//! translation into the picture ([`moru_picture::redraw`]).

mod sheet;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::stream::{self, FuturesUnordered, StreamExt};
use indexmap::IndexMap;
use moru_core::entry::in_target_language;
use moru_core::handlers::Handler;
use moru_core::scene::{RowRef, Scene, SceneKind, Shown};
use moru_llm::Part;
use moru_picture::{Colour, Image, Piece, Reading, Role as Kind};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::budget::Role;
use crate::caller::Caller;
use crate::job::{JobControl, JobDir, JobError, Pause, write_atomic};
use crate::lane::{
    EventSink, LaneEvent, LaneFile, Stage, TransportPolicy, WorkerFailure, WorkerStage,
    WorkerStatus,
};
use crate::model::TranslationModel;
use crate::prompt::{self, Messages};

const FILE: &str = "pictures.json";
/// Changes when pictures are read in another way, so that a job reads them
/// again instead of taking an earlier one's word.
const READ_BY: u32 = 1;
/// With more pictures than this, sheets of them tell first which have words.
pub(crate) const SHEET_FROM: usize = 10;
pub(crate) const PICTURES_ON_SHEET: usize = sheet::PICTURES;
const TRIES: usize = 2;
/// Requests in a row without a reading after which this model or its server
/// takes no pictures, whatever the catalog says.
const GIVE_UP_AFTER: usize = 6;
const MAX_PIECES: usize = 200;
const MAX_ABOUT_CHARS: usize = 80;

/// A picture that may have words in it.
#[derive(Clone)]
pub struct Drawn {
    /// The same for the same pixels, in every job.
    pub id: String,
    /// Where its rows go, and how their keys begin.
    pub file: String,
    pub key: String,
    /// Other files that are the same picture.
    pub also: Vec<String>,
    pub width: u32,
    pub height: u32,
    /// Its pixels, made when somebody looks: a map may have thousands.
    pub image: Arc<dyn Fn() -> Image + Send + Sync>,
    /// Single pixels show, as on a map in the game.
    pub coarse: bool,
    /// Where a player finds it, in English: `on the walls of the map "Alpine"`.
    pub place: String,
    /// Where a map shows it.
    pub shown: Vec<Shown>,
}

/// What was read in one picture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Read {
    pub file: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub coarse: bool,
    pub place: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shown: Vec<Shown>,
    #[serde(flatten)]
    pub reading: Reading,
}

/// What was read in a job's pictures, by their ids. One without words is in
/// here too, so nobody looks at it again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Readings {
    pub read: IndexMap<String, Read>,
    /// The ones nobody could read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<String>,
}

/// What an earlier job read, kept for the next one with the same picture.
#[derive(Serialize, Deserialize)]
struct Kept {
    by: u32,
    #[serde(flatten)]
    reading: Reading,
}

impl Read {
    fn of(drawn: &Drawn, reading: Reading) -> Self {
        Read {
            file: drawn.file.clone(),
            key: drawn.key.clone(),
            also: drawn.also.clone(),
            width: drawn.width,
            height: drawn.height,
            coarse: drawn.coarse,
            place: drawn.place.clone(),
            shown: drawn.shown.clone(),
            reading,
        }
    }

    /// The key of the row that has the piece at `at`. It ends in no number:
    /// rows that do are the lines of one text.
    pub fn row(&self, at: usize) -> String {
        format!("{}.{at}_text", self.key)
    }

    /// The pieces that are translated, with their place in the reading.
    pub fn words(&self) -> impl Iterator<Item = (usize, &Piece)> {
        self.reading.pieces.iter().enumerate().filter(|(_, piece)| {
            piece.role == Kind::Words && piece.text.chars().any(char::is_alphabetic)
        })
    }

    /// The new text of each piece, for [`moru_picture::redraw`].
    pub fn texts<'t>(&self, translated: impl Fn(&str) -> Option<&'t str>) -> Vec<Option<&'t str>> {
        let mut texts = vec![None; self.reading.pieces.len()];
        for (at, _) in self.words() {
            texts[at] = translated(&self.row(at));
        }
        texts
    }

    fn scene(&self, id: &str, target: &str) -> Option<Scene> {
        // The letters of these scripts are about twice as wide as the others'.
        let wide = matches!(
            target.split('_').next(),
            Some("ko" | "ja" | "zh" | "lzh" | "yue")
        );
        let (rows, notes): (Vec<usize>, Vec<String>) = self
            .words()
            .map(|(at, piece)| {
                let (letters, lines) =
                    moru_picture::room(self.width, self.height, piece, self.coarse);
                let letters = if wide { letters } else { letters * 9 / 5 };
                let note = match lines {
                    1 => format!("room for {letters} letters"),
                    _ => format!("room for {lines} lines of {letters} letters"),
                };
                (at, note)
            })
            .unzip();
        if rows.is_empty() {
            return None;
        }
        let shown = rows.iter().enumerate().flat_map(|(row, _)| {
            self.shown
                .iter()
                .cloned()
                .map(move |shown| Shown { row, ..shown })
        });
        Some(Scene {
            id: format!("{}#{id}", self.file),
            kind: SceneKind::World,
            about: self.about(),
            notes,
            shown: shown.collect(),
            rows: rows
                .iter()
                .map(|at| RowRef {
                    file: self.file.clone(),
                    key: self.row(*at),
                })
                .collect(),
        })
    }

    fn about(&self) -> String {
        let Read { place, reading, .. } = self;
        let what = match reading.about.as_str() {
            "" => String::new(),
            about => format!(" ({about})"),
        };
        format!(
            "Lettering in one picture{what} {place}. The translation is drawn in its place, \
             so keep it as short as the room for it"
        )
    }
}

impl Readings {
    /// The job's own; none before its pictures were read.
    pub fn load(job: &JobDir) -> Result<Readings, JobError> {
        let path = job.dir.join(FILE);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| JobError::Corrupt(path, error.to_string())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Readings::default()),
            Err(error) => Err(JobError::Io(path, error)),
        }
    }

    fn save(&self, job: &JobDir) -> Result<(), JobError> {
        let path = job.dir.join(FILE);
        let bytes = serde_json::to_vec(self).expect("readings serialize");
        write_atomic(&path, &bytes).map_err(|error| JobError::Io(path, error))
    }

    /// The rows of what was read. One that is in the target language already
    /// counts as translated.
    pub fn files(&self, source: &str, target: &str) -> Vec<LaneFile> {
        let mut files: IndexMap<&str, LaneFile> = IndexMap::new();
        for read in self.read.values() {
            for (at, piece) in read.words() {
                let file = files.entry(&read.file).or_insert_with(|| LaneFile {
                    path: read.file.clone(),
                    handler: Handler::World.name().to_owned(),
                    namespace: String::new(),
                    source: Default::default(),
                    existing: Default::default(),
                });
                let key = read.row(at);
                if in_target_language(source, target, &piece.text) {
                    file.existing.insert(key.clone(), piece.text.clone());
                }
                file.source.insert(key, piece.text.clone());
            }
        }
        files.into_values().collect()
    }

    /// One for each picture with words.
    pub fn scenes(&self, target: &str) -> Vec<Scene> {
        let scenes = self.read.iter();
        scenes
            .filter_map(|(id, read)| read.scene(id, target))
            .collect()
    }
}

/// How many pictures a run would have to read: neither the job nor an
/// earlier one did.
pub fn unread(job: Option<&JobDir>, drawn: &[Drawn], store: Option<&Path>) -> usize {
    let known = job.and_then(|job| Readings::load(job).ok());
    let known = known.unwrap_or_default();
    drawn
        .iter()
        .filter(|drawn| !known.read.contains_key(&drawn.id))
        .filter(|drawn| kept(store, &drawn.id).is_none())
        .count()
}

/// What reading a job's pictures uses besides the job.
pub(crate) struct PicturesRun<'a> {
    pub drawn: &'a [&'a Drawn],
    /// The folder readings are kept in for the person's next jobs.
    pub store: Option<&'a Path>,
    /// The first that sees reads.
    pub models: &'a [&'a dyn TranslationModel],
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    pub transport: &'a TransportPolicy,
}

/// Read the pictures nobody read yet, and keep with the job what is in all of
/// them. One that can't be read stays as it is: a picture never fails a job.
/// `Err` when the provider or the budget ended the run; what was read until
/// then is kept.
pub(crate) async fn read(job: &JobDir, run: PicturesRun<'_>) -> Result<Readings, Pause> {
    let mut readings = Readings::load(job).unwrap_or_default();
    let before = readings.clone();
    let mut left: Vec<&Drawn> = Vec::new();
    for drawn in run.drawn {
        if readings.read.contains_key(&drawn.id) {
            continue;
        }
        match kept(run.store, &drawn.id) {
            Some(reading) => {
                let read = Read::of(drawn, reading);
                readings.read.insert(drawn.id.clone(), read);
            }
            None => left.push(drawn),
        }
    }
    let model = run.models.iter().find(|model| model.sees());
    let pause = match model {
        Some(model) if !left.is_empty() => {
            let caller = Caller::new(
                job,
                *model,
                Role::Terms,
                run.control,
                run.events,
                run.transport,
                job.record.options.max_concurrent.max(1),
            );
            let reader = Reader {
                caller,
                run: &run,
                source: &job.record.source,
                target: &job.record.target,
                in_vain: AtomicUsize::new(0),
                given_up: CancellationToken::new(),
            };
            reader.read(&left, &mut readings).await;
            reader.caller.pause()
        }
        _ => None,
    };
    let order: HashMap<&str, usize> = run
        .drawn
        .iter()
        .enumerate()
        .map(|(at, drawn)| (drawn.id.as_str(), at))
        .collect();
    readings
        .read
        .sort_by_key(|id, _| order.get(id.as_str()).copied().unwrap_or(usize::MAX));
    readings.unread = left
        .iter()
        .filter(|drawn| !readings.read.contains_key(&drawn.id))
        .map(|drawn| drawn.id.clone())
        .collect();
    if readings != before
        && let Err(error) = readings.save(job)
    {
        moru_core::warn!("keeping what pictures say: {error}");
    }
    match pause {
        Some(pause) => Err(pause),
        None => Ok(readings),
    }
}

fn kept_at(store: &Path, id: &str) -> PathBuf {
    store.join(id).with_extension("json")
}

fn kept(store: Option<&Path>, id: &str) -> Option<Reading> {
    let bytes = fs::read(kept_at(store?, id)).ok()?;
    let kept: Kept = serde_json::from_slice(&bytes).ok()?;
    (kept.by == READ_BY).then_some(kept.reading)
}

fn keep(store: Option<&Path>, id: &str, reading: &Reading) {
    let Some(store) = store else { return };
    let bytes = serde_json::to_vec(&Kept {
        by: READ_BY,
        reading: reading.clone(),
    });
    let written = fs::create_dir_all(store)
        .and_then(|()| write_atomic(&kept_at(store, id), &bytes.expect("a reading serializes")));
    if let Err(error) = written {
        moru_core::warn!("keeping what a picture says: {error}");
    }
}

struct Reader<'a> {
    caller: Caller<'a>,
    run: &'a PicturesRun<'a>,
    source: &'a str,
    target: &'a str,
    /// Requests without a reading since the last one that gave some.
    in_vain: AtomicUsize,
    /// The pictures left stay as they are, and the job goes on.
    given_up: CancellationToken,
}

impl Reader<'_> {
    async fn read(&self, left: &[&Drawn], readings: &mut Readings) {
        let tell = |done: usize| {
            (self.run.events)(&LaneEvent::Stage {
                stage: Stage::Pictures,
                done,
                total: left.len(),
            });
        };
        tell(0);
        let mut done = 0;
        let mut take = |drawn: &Drawn, reading: Reading| {
            keep(self.run.store, &drawn.id, &reading);
            let read = Read::of(drawn, reading);
            readings.read.insert(drawn.id.clone(), read);
        };
        let mut with_words = left.to_vec();
        if left.len() > SHEET_FROM {
            let plain = self.without_words(left).await;
            with_words.retain(|drawn| !plain.contains(drawn.id.as_str()));
            for drawn in left.iter().filter(|d| plain.contains(d.id.as_str())) {
                take(drawn, Reading::default());
            }
            done += plain.len();
            tell(done);
        }
        let at_once = self.caller.limiter.maximum();
        let mut queue = with_words.into_iter().enumerate();
        let mut running = FuturesUnordered::new();
        loop {
            while running.len() < at_once
                && !self.run.control.is_stopping()
                && !self.given_up.is_cancelled()
                && let Some((at, drawn)) = queue.next()
            {
                running.push(async move { (drawn, self.picture(at as u64, drawn).await) });
            }
            let Some((drawn, reading)) = running.next().await else {
                return;
            };
            if let Some(reading) = reading {
                take(drawn, reading);
            }
            done += 1;
            tell(done);
        }
    }

    /// What the model makes of its answer about `picture`. `None` once
    /// nothing is asked any more.
    async fn asked<T>(
        &self,
        messages: &Messages,
        picture: &Part,
        understood: impl FnOnce(&str) -> Option<T>,
    ) -> Option<Option<T>> {
        let answer = tokio::select! {
            biased;
            () = self.given_up.cancelled() => return None,
            answer = self.caller.ask_about(messages, picture) => answer?,
        };
        let understood = answer.ok().and_then(|answer| understood(&answer));
        if understood.is_some() {
            self.in_vain.store(0, Ordering::Relaxed);
        } else if self.in_vain.fetch_add(1, Ordering::Relaxed) + 1 >= GIVE_UP_AFTER {
            self.given_up.cancel();
        }
        Some(understood)
    }

    /// Which of `all` show nothing to read, as far as sheets of them can tell.
    async fn without_words<'d>(&self, all: &[&'d Drawn]) -> HashSet<&'d str> {
        let sheets = all.chunks(sheet::PICTURES).map(async |some| {
            let drawn: Vec<_> = some.iter().map(|drawn| drawn.image.clone()).collect();
            let picture = tokio::task::spawn_blocking(move || {
                let images: Vec<Image> = drawn.iter().map(|image| image()).collect();
                part(sheet::numbered(&images))
            });
            let picture = picture.await.ok()?;
            let messages = prompt::picking(some.len());
            let told = |answer: &str| -> Option<HashSet<u64>> {
                let answer = prompt::parse_object(answer).ok()?;
                let words = answer.get("words")?.as_array()?;
                Some(words.iter().filter_map(Value::as_u64).collect())
            };
            let words = self.asked(&messages, &picture, told).await??;
            let numbered = some.iter().zip(1u64..);
            let plain = numbered.filter(|(_, number)| !words.contains(number));
            Some(
                plain
                    .map(|(drawn, _)| drawn.id.as_str())
                    .collect::<Vec<_>>(),
            )
        });
        // A modpack may have a thousand: only the sheets asked about are in
        // memory.
        let at_once = self.caller.limiter.maximum();
        let plain: Vec<_> = stream::iter(sheets)
            .buffer_unordered(at_once)
            .collect()
            .await;
        // Pictures on a sheet nobody could read are looked at one by one.
        plain.into_iter().flatten().flatten().collect()
    }

    async fn picture(&self, request_id: u64, drawn: &Drawn) -> Option<Reading> {
        (self.run.events)(&LaneEvent::BatchStarted {
            request_id,
            file: drawn.file.clone(),
            key: drawn.key.clone(),
            entries: 1,
            stage: WorkerStage::Pictures,
            samples: Vec::new(),
        });
        let messages = prompt::pictures(self.source, self.target, &drawn.place);
        let image = (drawn.image)();
        let picture = part(sheet::alone(&image));
        let mut best: Option<(usize, Reading)> = None;
        for _ in 0..TRIES {
            let told = |answer: &str| understood(answer, &image);
            let Some(answer) = self.asked(&messages, &picture, told).await else {
                break;
            };
            let Some((lost, reading)) = answer else {
                continue;
            };
            if best.as_ref().is_none_or(|(fewest, _)| lost < *fewest) {
                best = Some((lost, reading));
            }
            if lost == 0 {
                break;
            }
        }
        let status = match &best {
            Some(_) => WorkerStatus::Success,
            None if self.run.control.is_stopping() => WorkerStatus::Cancelled,
            None => WorkerStatus::Error,
        };
        (self.run.events)(&LaneEvent::BatchFinished {
            request_id,
            status,
            reason: (status == WorkerStatus::Error).then_some(WorkerFailure::Output),
            samples: Vec::new(),
        });
        best.map(|(_, reading)| reading)
    }
}

fn part(png: Vec<u8>) -> Part {
    Part::Image {
        data: BASE64.encode(png),
        mime_type: "image/png".to_owned(),
    }
}

/// What a model answered about `image`, its boxes put right, and how many
/// pieces were not where it said. `None` when that is no reading.
fn understood(answer: &str, image: &Image) -> Option<(usize, Reading)> {
    let answer = prompt::parse_object(answer).ok()?;
    let told = answer.get("pieces")?.as_array()?;
    let pieces: Vec<Piece> = told
        .iter()
        .take(MAX_PIECES)
        .filter_map(|told| piece(told.as_object()?))
        .collect();
    if pieces.is_empty() && !told.is_empty() {
        return None;
    }
    let about = answer
        .get("about")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let about: String = about.chars().take(MAX_ABOUT_CHARS).collect();
    let scale = Scale::of(&pieces, image);
    let settled = |swapped: bool| {
        let pieces = pieces.iter().map(|piece| Piece {
            bounds: scale.thousandths(piece.bounds, swapped),
            ..piece.clone()
        });
        let mut reading = Reading {
            about: about.trim().to_owned(),
            pieces: pieces.collect(),
        };
        let right = moru_picture::settle(image, &mut reading);
        let lost = told.len().min(MAX_PIECES) - reading.pieces.len();
        (right, (lost, reading))
    };
    let (right, understood) = settled(false);
    // Some models are used to telling the top before the left.
    if right * 2 < pieces.len() {
        let (more, other) = settled(true);
        if more > right {
            return Some(other);
        }
    }
    Some(understood)
}

/// What a model counts its boxes in: thousandths as it was asked to, or else
/// parts of one or the pixels it got.
struct Scale([f32; 2]);

impl Scale {
    fn of(pieces: &[Piece], image: &Image) -> Self {
        let ends = pieces.iter().flat_map(|piece| piece.bounds);
        let most = ends.fold(0.0, f32::max);
        let (width, height) = sheet::size(image);
        Scale(match most {
            most if most <= 1.0 => [1000.0; 2],
            most if most <= 1000.0 => [1.0; 2],
            _ => [1000.0 / width as f32, 1000.0 / height as f32],
        })
    }

    fn thousandths(&self, bounds: [f32; 4], swapped: bool) -> [f32; 4] {
        let [a, b, c, d] = match (swapped, bounds) {
            (false, bounds) => bounds,
            (true, [top, left, bottom, right]) => [left, top, right, bottom],
        };
        let Scale([x, y]) = self;
        [a.min(c) * x, b.min(d) * y, a.max(c) * x, b.max(d) * y]
    }
}

/// A piece as far as it can be read: what it is and how it looks may be
/// missing, but not what it says, where it is and its colour.
fn piece(told: &Map<String, Value>) -> Option<Piece> {
    let number = |value: &Value| -> Option<f32> {
        let number = value
            .as_f64()
            .or_else(|| value.as_str()?.trim().parse().ok())?;
        number.is_finite().then_some(number as f32)
    };
    let text = told.get("text")?.as_str()?.trim();
    let bounds: Option<Vec<f32>> = told.get("box")?.as_array()?.iter().map(number).collect();
    let colour = |name: &str| Colour::deserialize(told.get(name)?).ok();
    (!text.is_empty()).then_some(Piece {
        text: text.to_owned(),
        bounds: bounds?.try_into().ok()?,
        angle: told.get("angle").and_then(number).unwrap_or_default() % 360.0,
        align: known(told, "align"),
        role: known(told, "role"),
        face: known(told, "face"),
        weight: known(told, "weight"),
        color: colour("color")?,
        outline: colour("outline"),
        depth: colour("depth"),
    })
}

fn known<T: DeserializeOwned + Default>(told: &Map<String, Value>, name: &str) -> T {
    told.get(name)
        .and_then(|value| T::deserialize(value).ok())
        .unwrap_or_default()
}
