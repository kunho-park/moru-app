//! moru in a browser: what moru.gg needs to put a shared translation into the
//! map a player picked, without the map leaving their computer. It runs in a
//! worker, where a picked file can be read a piece at a time.

mod picked;
mod saved;
mod trouble;

use std::sync::Arc;

use js_sys::{Function, Object, Reflect};
use moru_core::parsers::Entries;
use moru_core::world::Storage;
use moru_core::world::patch::{self, CopyStep, Patch};
use picked::Picked;
use saved::Saved;
use trouble::{Kind, Trouble};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TYPES: &str = r#"
/** A map's ZIP: the file a person picked, in a worker, or its bytes. */
export type MapZip = Blob | Uint8Array;

/** What is in a `.moru-map` file. */
export interface PatchInfo {
  /** What the map is called. */
  map: string;
  /** The game version that last saved it. */
  version: string | null;
  source: string;
  target: string;
  /** Translated texts. */
  rows: number;
}

/** What is being done, and in this order. */
export type Step = 'read' | 'translate' | 'write';

export interface Applied {
  /** The translated map. */
  zip: Blob;
  /** Whether the patch was made from this very version of the map. */
  same: boolean;
  /** Texts of the patch that are in the translated map. */
  written: number;
  /** Texts of the map that the patch says nothing about. */
  missing: number;
}

/** Every function throws an `Error` with one of these as its `kind`. */
export type Kind =
  | 'not-a-zip' | 'damaged' | 'encrypted' | 'method' | 'unreadable'
  | 'not-a-map' | 'bedrock' | 'several' | 'old' | 'too-large' | 'no-room'
  | 'another-map' | 'patch' | 'newer-patch';
"#;

type Result<T, E = Trouble> = std::result::Result<T, E>;

/// What tells the map in a zip from any other, whoever has played it.
#[wasm_bindgen]
pub fn fingerprint(
    #[wasm_bindgen(unchecked_param_type = "MapZip")] zip: &JsValue,
) -> Result<String> {
    let map = Picked::new(zip)?;
    patch::fingerprint_of(Arc::new(map.clone())).map_err(|error| map.trouble(error))
}

/// What a patch says about itself.
#[wasm_bindgen(unchecked_return_type = "PatchInfo")]
pub fn describe(patch: &[u8]) -> Result<Object> {
    let patch = Patch::read(patch).map_err(Trouble::with_patch)?;
    Ok(object([
        ("map", patch.map.as_str().into()),
        (
            "version",
            patch
                .release
                .as_deref()
                .map_or(JsValue::NULL, JsValue::from),
        ),
        ("source", patch.source.as_str().into()),
        ("target", patch.target.as_str().into()),
        ("rows", count(patch.translated())),
    ]))
}

/// The map in `zip` with a patch's translation, its world in a folder called
/// `name`. `progress` hears how many bytes of how many a step has behind it.
/// `game` is asked for the game's own language file of a locale, as text, when
/// the map brings one: its lines aren't counted as missing.
#[wasm_bindgen(unchecked_return_type = "Applied")]
pub fn apply(
    #[wasm_bindgen(unchecked_param_type = "MapZip")] zip: &JsValue,
    patch: &[u8],
    name: &str,
    #[wasm_bindgen(unchecked_param_type = "(step: Step, done: number, of: number) => void")]
    progress: &Function,
    #[wasm_bindgen(unchecked_optional_param_type = "(locale: string) => string | null")]
    game: Option<Function>,
) -> Result<Object> {
    let patch = Patch::read(patch).map_err(Trouble::with_patch)?;
    let map = Picked::new(zip)?;
    let mut out = Saved::new();
    let progress = |step: CopyStep, done: u64, of: u64| {
        let step = match step {
            CopyStep::Read => "read",
            CopyStep::Translate => "translate",
            CopyStep::Write => "write",
        };
        let _ = progress.call3(
            &JsValue::NULL,
            &step.into(),
            &(done as f64).into(),
            &(of as f64).into(),
        );
    };
    let game = |locale: &str| -> Option<Entries> {
        let file = game.as_ref()?.call1(&JsValue::NULL, &locale.into()).ok()?;
        serde_json::from_str(&file.as_string()?).ok()
    };
    let applied = patch::apply_to(
        Arc::new(map.clone()),
        &patch,
        name,
        &mut out,
        &progress,
        &game,
    )
    .map_err(|error| map.trouble(error))?;
    let zip = out
        .into_blob()
        .map_err(|error| Trouble::new(Kind::NoRoom, error.to_string()))?;
    Ok(object([
        ("zip", zip.into()),
        ("same", applied.same.into()),
        ("written", count(applied.written)),
        ("missing", count(applied.missing)),
    ]))
}

fn count(rows: usize) -> JsValue {
    (rows as f64).into()
}

fn object<const N: usize>(fields: [(&str, JsValue); N]) -> Object {
    let object = Object::new();
    for (name, value) in fields {
        // Only an object that is frozen refuses a value.
        let _ = Reflect::set(&object, &name.into(), &value);
    }
    object
}

impl Picked {
    fn trouble(&self, message: String) -> Trouble {
        match self.is_lost() {
            true => Trouble::new(Kind::Unreadable, message),
            false => Trouble::with_map(message, self as &dyn Storage),
        }
    }
}
