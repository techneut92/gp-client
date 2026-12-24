//! The file chooser (1.10) on Windows: GPUI's own dialog, which takes neither a title nor file types.

use std::path::PathBuf;

use gpui_kit::{App, PathPromptOptions, SharedString, Task, Window};

/// One entry of the dialog's file type list: a label and its glob patterns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
  pub label: SharedString,
  pub patterns: Vec<SharedString>,
}

/// Asks for one file. `Ok(None)` when the user cancels.
#[expect(
  clippy::disallowed_methods,
  reason = "the dialog of the system, for which there is no portal here"
)]
pub fn open_file(
  _window: &Window,
  _title: impl Into<SharedString>,
  _filters: Vec<Filter>,
  cx: &App,
) -> Task<anyhow::Result<Option<PathBuf>>> {
  let answer = cx.prompt_for_paths(PathPromptOptions {
    files: true,
    directories: false,
    multiple: false,
    // The text of the button, for which Windows has its own word.
    prompt: None,
  });
  cx.spawn(async move |_| {
    let files = answer.await??;
    Ok(files.and_then(|files| files.into_iter().next()))
  })
}
