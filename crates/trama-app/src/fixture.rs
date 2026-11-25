//! Fixed data for the editor spike (#135): the end of a thread with a draft in the composer, as
//! in image 8 of the M6 grill. The app does not open the runtime yet.

/// The end of the last agent reply, read-only in the transcript.
pub const HISTORY: &str = "\
- cortex-api and cortex-infra had no open PRs. Nothing to review there.
- The artifacts of each round live in `.pr-autopilot/<number>/iter-1/` inside each repo. A rerun with `--resolve` picks up from them.
- Natural next step: handle the 2 blockers on #1. That needs a flow decision. Does `develop` stay in the process, or does the flow become trunk-based on `main` without the deploy table line?";

/// The draft at the end of the transcript, editable.
pub const DRAFT: &str = "\
Look how text can be typed here:
![image](pasted-screenshot)
And you can paste images and they show up

## look at the headings

Lists, **bold** and *italic* render too:
- first item
- second item

It accepts markdown";

/// The pasted image of the draft.
pub const PASTED_IMAGE: &[u8] = include_bytes!("../assets/pasted-screenshot.png");

/// The pasted image's size in pixels.
pub const PASTED_IMAGE_SIZE: (f32, f32) = (840.0, 520.0);

pub const THREAD_TITLE: &str = "Ask for current status in cortex";
pub const PROJECT: &str = "cortex";
pub const BRANCH: &str = "main";
pub const MODEL: &str = "kimi-for-coding";
pub const USER_INITIALS: &str = "FO";
