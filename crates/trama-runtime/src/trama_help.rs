//! The built-in `trama-help` skill (#173, L85), as the reference's `delta-help`: the agent loads
//! it on demand to answer how to use Trama, and "Ask about using Trama" in the `@` picker only
//! points to it. Like the reference's, it is listed for the model and is not in the `/` menu.
//!
//! The reference downloads its product guide; Trama's ships inside the binary: the overview of the
//! palette's Ask and the README. The reference of the settings stays behind the `trama_settings`
//! tool, which returns it with the schema.

use trama_extensions::{Skill, builtin_skill};

/// The skill's name.
pub const NAME: &str = "trama-help";

const SKILL: &str = include_str!("trama_help/SKILL.md");
const OVERVIEW: &str = include_str!("palette_ask/trama_101.md");
const README: &str = include_str!("../../../README.md");

/// The skill, with the product guide after its instructions.
pub fn skill() -> Skill {
    let text = format!(
        "{}\n\n### Overview\n\n{}\n\n### README.md\n\n{}",
        SKILL.trim_end(),
        OVERVIEW.trim_end(),
        README.trim_end()
    );
    builtin_skill(NAME, &text)
}
