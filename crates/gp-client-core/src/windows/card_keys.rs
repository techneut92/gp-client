//! Which keys of smart cards can be reached now. An open of a key waits while its card works for someone else, so all
//! of them are opened on one thread of their own, and nobody waits for that longer than a limit.

use std::sync::{Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// The key specs to open a key with: none, AT_SIGNATURE and AT_KEYEXCHANGE. A container of the older kind has its keys
/// by their use. The service tries the same.
const SPECS: [u32; 3] = [0, 2, 1];

/// There is no card. The service of Windows for smart cards ends with the last reader.
const NO_CARD: [u32; 7] = [
  0x8010_000C, // SCARD_E_NO_SMARTCARD
  0x8010_0069, // SCARD_W_REMOVED_CARD
  0x8010_002E, // SCARD_E_NO_READERS_AVAILABLE
  0x8010_0017, // SCARD_E_READER_UNAVAILABLE
  0x8010_0009, // SCARD_E_UNKNOWN_READER
  0x8010_001D, // SCARD_E_NO_SERVICE
  0x8010_001E, // SCARD_E_SERVICE_STOPPED
];

/// There is a card, without this key.
const NO_KEY: [u32; 3] = [
  0x8009_0016, // NTE_BAD_KEYSET
  0x8009_000D, // NTE_NO_KEY
  0x8010_0030, // SCARD_E_NO_KEY_CONTAINER
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
  There,
  Gone,
  /// Not at the computer that the user sits at. This one can have it all the same.
  Hidden,
  /// Another answer says nothing of the card.
  Unclear(u32),
  /// No answer within the limit.
  Late,
}

/// `open` tries one key spec and gives the code of Windows, which is 0 for a key that opened. A `remote` session has the
/// readers of the other computer. The service has those of this one, and decides at a connect.
fn state(remote: bool, open: impl Fn(u32) -> i32) -> Key {
  let gone = if remote { Key::Hidden } else { Key::Gone };
  for spec in SPECS {
    match open(spec).cast_unsigned() {
      0 => return Key::There,
      code if NO_CARD.contains(&code) => return gone,
      code if NO_KEY.contains(&code) => {}
      code => return Key::Unclear(code),
    }
  }
  gone
}

struct Question {
  containers: Vec<String>,
  /// Gets `None` when it is the turn of this question, then the state of each key.
  answers: mpsc::Sender<Option<Key>>,
}

pub(crate) struct Keys {
  limit: Duration,
  questions: mpsc::Sender<Question>,
  /// The unclear answers that the log has: a question for a PIN looks every other second.
  logged: Mutex<Vec<Key>>,
}

impl Keys {
  /// `provider` opens the provider of Windows for smart cards, to open keys by container and key spec. It is called
  /// for each question, since a provider that is open may not see the readers that come after it. So is `remote`, which
  /// says whether this is a session of remote desktop.
  pub fn new<P: Fn(&str, u32) -> i32>(
    limit: Duration,
    remote: impl Fn() -> bool + Send + 'static,
    provider: impl Fn() -> Result<P, i32> + Send + 'static,
  ) -> Self {
    let (questions, asked) = mpsc::channel();
    let started = std::thread::Builder::new()
      .name("card-keys".into())
      .spawn(move || answer(&asked, remote, provider));
    if let Err(e) = started {
      tracing::warn!("no thread to look for smart cards: {e}");
    }
    Self {
      limit,
      questions,
      logged: Mutex::default(),
    }
  }

  /// Which of these keys are not there, alone or with their card. One without a clear answer counts as there. Blocks,
  /// up to the limit.
  pub fn gone(&self, containers: Vec<String>) -> Vec<bool> {
    let keys = self.states(containers);
    let mut unclear = Vec::new();
    for key in &keys {
      if matches!(key, Key::Hidden | Key::Unclear(_) | Key::Late) && !unclear.contains(key) {
        unclear.push(*key);
      }
    }
    let mut logged = self.logged.lock().unwrap_or_else(PoisonError::into_inner);
    if *logged != unclear {
      for key in &unclear {
        match key {
          Key::Unclear(code) => tracing::warn!("unknown whether a smart card is there: 0x{code:08X}"),
          Key::Hidden => tracing::warn!("unknown whether a smart card is there: this is a remote session"),
          _ => tracing::warn!(
            "unknown whether a smart card is there: no answer within {:?}",
            self.limit
          ),
        }
      }
      *logged = unclear;
    }
    keys.into_iter().map(|key| key == Key::Gone).collect()
  }

  fn states(&self, containers: Vec<String>) -> Vec<Key> {
    let mut keys = Vec::new();
    let count = containers.len();
    if count == 0 {
      return keys;
    }
    let deadline = Instant::now() + self.limit;
    let (sender, answers) = mpsc::channel();
    let _ = self.questions.send(Question {
      containers,
      answers: sender,
    });
    while keys.len() < count {
      match answers.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(key) => keys.extend(key),
        Err(_) => break,
      }
    }
    keys.resize(count, Key::Late);
    keys
  }
}

/// Answers until nobody can ask any more. A question whose asker did not wait for its turn is left out.
fn answer<P: Fn(&str, u32) -> i32>(
  asked: &mpsc::Receiver<Question>,
  remote: impl Fn() -> bool,
  provider: impl Fn() -> Result<P, i32>,
) {
  for Question { containers, answers } in asked {
    if answers.send(None).is_err() {
      continue;
    }
    let (remote, provider) = (remote(), provider());
    for container in containers {
      let key = match &provider {
        Ok(open) => state(remote, |spec| open(&container, spec)),
        Err(code) => state(remote, |_| *code),
      };
      if answers.send(Some(key)).is_err() {
        break;
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;
  use std::sync::atomic::{AtomicBool, Ordering};

  use super::*;

  const OPENED: u32 = 0;
  const NO_SMARTCARD: u32 = 0x8010_000C;
  const BAD_KEYSET: u32 = 0x8009_0016;
  const SILENT_CONTEXT: u32 = 0x8009_0022;
  const LONG: Duration = Duration::from_secs(60);

  /// The state of a key that gives these codes in turn, and how often it was tried.
  fn tried(codes: &[u32]) -> (Key, usize) {
    tried_in(false, codes)
  }

  fn tried_in(remote: bool, codes: &[u32]) -> (Key, usize) {
    let tries = std::cell::Cell::new(0);
    let key = state(remote, |spec| {
      let at = tries.replace(tries.get() + 1);
      assert_eq!(spec, SPECS[at]);
      codes[at].cast_signed()
    });
    (key, tries.get())
  }

  #[test]
  fn only_an_answer_that_names_the_card_or_the_key_says_that_it_is_gone() {
    for code in NO_CARD {
      assert_eq!(tried(&[code]), (Key::Gone, 1), "{code:#x}");
    }
    for code in NO_KEY {
      assert_eq!(tried(&[code, code, code]), (Key::Gone, 3), "{code:#x}");
      assert_eq!(tried(&[code, OPENED]), (Key::There, 2), "{code:#x}: by its use");
      assert_eq!(tried(&[code, code, OPENED]), (Key::There, 3), "{code:#x}: by its use");
    }
    assert_eq!(tried(&[OPENED]), (Key::There, 1));
    // NTE_SILENT_CONTEXT, SCARD_W_UNPOWERED_CARD, SCARD_E_SHARING_VIOLATION, NTE_NOT_FOUND, NTE_FAIL
    for code in [SILENT_CONTEXT, 0x8010_0067, 0x8010_000B, 0x8009_0011, 0x8009_0020] {
      assert_eq!(tried(&[code]), (Key::Unclear(code), 1), "{code:#x}");
      assert_eq!(tried(&[BAD_KEYSET, code]), (Key::Unclear(code), 2), "{code:#x}");
    }
  }

  #[test]
  fn a_remote_session_does_not_say_that_a_card_is_gone() {
    for code in NO_CARD {
      assert_eq!(tried_in(true, &[code]), (Key::Hidden, 1), "{code:#x}");
    }
    for code in NO_KEY {
      assert_eq!(tried_in(true, &[code, code, code]), (Key::Hidden, 3), "{code:#x}");
      assert_eq!(
        tried_in(true, &[code, OPENED]),
        (Key::There, 2),
        "{code:#x}: by its use"
      );
    }
    assert_eq!(tried_in(true, &[OPENED]), (Key::There, 1));
    assert_eq!(tried_in(true, &[SILENT_CONTEXT]), (Key::Unclear(SILENT_CONTEXT), 1));
  }

  #[test]
  fn a_session_can_become_remote_and_come_back() {
    let remote = Arc::new(AtomicBool::new(false));
    let keys = {
      let remote = Arc::clone(&remote);
      let remote = move || remote.load(Ordering::Relaxed);
      Keys::new(LONG, remote, || Ok(|_: &str, _| NO_SMARTCARD.cast_signed()))
    };
    for (now, gone) in [(false, true), (true, false), (false, true)] {
      remote.store(now, Ordering::Relaxed);
      assert_eq!(keys.gone(names(&["one", "two"])), [gone, gone], "remote: {now}");
    }
  }

  fn keys(limit: Duration, open: fn(&str) -> u32) -> Keys {
    let provider = move || Ok(move |container: &str, _| open(container).cast_signed());
    Keys::new(limit, || false, provider)
  }

  fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
  }

  #[test]
  fn each_key_gets_its_own_answer() {
    let keys = keys(LONG, |container| match container {
      "in" => OPENED,
      "out" => NO_SMARTCARD,
      "other card" => BAD_KEYSET,
      _ => SILENT_CONTEXT,
    });
    let gone = keys.gone(names(&["in", "out", "odd", "other card", "in"]));
    assert_eq!(gone, [false, true, false, true, false]);
    assert_eq!(keys.gone(Vec::new()), [false; 0]);
  }

  #[test]
  fn a_provider_that_does_not_open_answers_for_every_key() {
    type Open = fn(&str, u32) -> i32;
    let gone = |code: u32| {
      let provider = move || Err::<Open, _>(code.cast_signed());
      Keys::new(LONG, || false, provider).gone(names(&["one", "two"]))
    };
    assert_eq!(gone(0x8009_000E), [false, false], "NTE_NO_MEMORY");
    assert_eq!(
      gone(0x8010_001D),
      [true, true],
      "SCARD_E_NO_SERVICE: there is no reader"
    );
  }

  #[test]
  fn a_card_that_does_not_answer_holds_up_nobody_and_later_questions_find_it() {
    let card = Arc::new(Mutex::new(()));
    let opened = Arc::new(Mutex::new(Vec::new()));
    let keys = {
      let (card, opened) = (Arc::clone(&card), Arc::clone(&opened));
      let provider = move || {
        let (card, opened) = (Arc::clone(&card), Arc::clone(&opened));
        Ok(move |container: &str, _| {
          if container == "busy" {
            drop(card.lock());
          }
          opened.lock().unwrap().push(container.to_owned());
          NO_SMARTCARD.cast_signed()
        })
      };
      Keys::new(Duration::from_secs(1), || false, provider)
    };
    let working = card.lock().unwrap();
    assert_eq!(keys.gone(names(&["out", "busy", "after"])), [true, false, false]);
    assert_eq!(keys.gone(names(&["given up"])), [false]);
    drop(working);
    let deadline = Instant::now() + LONG;
    while keys.gone(names(&["now"])) != [true] {
      assert!(Instant::now() < deadline);
    }
    let opened = opened.lock().unwrap();
    assert!(!opened.contains(&"given up".to_owned()), "nobody waits for it");
    assert!(!opened.contains(&"after".to_owned()), "nobody waits for it");
  }
}
