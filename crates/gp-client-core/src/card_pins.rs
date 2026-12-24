//! The PINs that a smart card refused while the app runs. A card locks after a few wrong ones, so none of them goes to
//! a card again by itself. Two certificates can be on one card, and nothing here tells, so it holds for all of them.

use std::sync::{Arc, Weak};

use tokio_util::sync::CancellationToken;

use crate::protocol::{FailureKind, Secret};

/// A PIN with the certificate whose card got it, as [`Identity::cert_uri`](crate::identity::Identity::cert_uri) names
/// that.
pub(crate) type Given = (String, Secret);

/// A card looks at the PIN, until this is dropped.
pub(crate) struct Look {
  pin: Secret,
  over: CancellationToken,
}

impl Drop for Look {
  fn drop(&mut self) {
    self.over.cancel();
  }
}

#[derive(Default)]
pub(crate) struct CardPins {
  /// The one of the attempt that the backend has.
  given: Option<Given>,
  looks: Vec<Weak<Look>>,
  refused: Vec<(Given, FailureKind)>,
}

/// Whether the card refused the PIN, as `failure` says.
pub fn refuses_pin(failure: &FailureKind) -> bool {
  matches!(
    failure,
    FailureKind::PinIncorrect | FailureKind::PinRejected | FailureKind::PinLocked
  )
}

impl CardPins {
  /// How a card refused `pin` before. Then it goes to no card.
  pub fn refused(&self, pin: &Secret) -> Option<&FailureKind> {
    let kinds = || {
      let refused = self.refused.iter().filter(|((_, refused), _)| refused == pin);
      refused.map(|(_, kind)| kind)
    };
    kinds()
      .find(|kind| **kind == FailureKind::PinIncorrect)
      .or_else(|| kinds().last())
  }

  /// Whether the card of this certificate refused the PIN.
  pub fn refused_by_its_card(&self, given: &Given) -> bool {
    self.refused.iter().any(|(refused, _)| refused == given)
  }

  /// The user typed `pin`, so it can go to a card again, unless one called it incorrect: a locked card did not look at
  /// it, and one that rejected it may never have got it.
  pub fn typed(&mut self, pin: &Secret) {
    self
      .refused
      .retain(|((_, refused), kind)| refused != pin || *kind == FailureKind::PinIncorrect);
  }

  /// The look at `pin` that goes on: the token is cancelled at its end.
  pub fn looking(&self, pin: &Secret) -> Option<CancellationToken> {
    let mut looks = self.looks.iter().filter_map(Weak::upgrade);
    looks.find(|look| look.pin == *pin).map(|look| look.over.clone())
  }

  /// Begins a look at `pin`, unless a card refused it.
  pub fn look(&mut self, pin: &Secret) -> Result<Arc<Look>, FailureKind> {
    if let Some(kind) = self.refused(pin) {
      return Err(kind.clone());
    }
    let look = Arc::new(Look {
      pin: pin.clone(),
      over: CancellationToken::new(),
    });
    self.looks.retain(|look| look.strong_count() > 0);
    self.looks.push(Arc::downgrade(&look));
    Ok(look)
  }

  /// The backend gets `given` for an attempt.
  pub fn give(&mut self, given: Given) {
    self.given = Some(given);
  }

  /// The attempt ended, with `failure` when it failed. Gives the PIN when the card refused it.
  pub fn ended(&mut self, failure: Option<&FailureKind>) -> Option<Given> {
    let given = self.given.take()?;
    self.refuse(&given, failure?).then_some(given)
  }

  /// Keeps `given` when `failure` is its refusal, and says whether it is.
  pub fn refuse(&mut self, given: &Given, failure: &FailureKind) -> bool {
    if !refuses_pin(failure) || given.1.expose().is_empty() {
      return false;
    }
    let incorrect = (given.clone(), FailureKind::PinIncorrect);
    if !self.refused.contains(&incorrect) {
      self.refused.retain(|(refused, _)| refused != given);
      self.refused.push((given.clone(), failure.clone()));
    }
    true
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_refused_pin_stays_refused() {
    let (pin, other) = (Secret::new("111111"), Secret::new("222222"));
    let mut pins = CardPins::default();
    let mut attempt = |pin: &Secret, failure: Option<&FailureKind>| {
      pins.give(("one".into(), pin.clone()));
      let refused = pins
        .ended(failure)
        .is_some_and(|given| given == ("one".into(), pin.clone()));
      (refused, pins.refused(pin).cloned())
    };
    assert_eq!(attempt(&other, None), (false, None));
    assert_eq!(attempt(&other, Some(&FailureKind::TokenRemoved)), (false, None));
    // The answer to a PIN that is not the one in use says nothing about the card.
    assert_eq!(attempt(&other, Some(&FailureKind::TokenError)), (false, None));
    let wrong = Some(FailureKind::PinIncorrect);
    assert_eq!(attempt(&pin, wrong.as_ref()), (true, wrong.clone()));
    let locked = Some(FailureKind::PinLocked);
    assert_eq!(attempt(&other, locked.as_ref()), (true, locked.clone()));
    assert!(pins.ended(wrong.as_ref()).is_none(), "no PIN was given");
    let none = ("one".into(), Secret::default());
    assert!(!pins.refuse(&none, &FailureKind::PinIncorrect), "no PIN");
  }

  /// Another card can have the same PIN, and there it can be right.
  #[test]
  fn a_refusal_is_of_one_card_and_holds_the_pin_back_for_all() {
    let given = |certificate: &str| (certificate.to_owned(), Secret::new("111111"));
    let (one, two) = (given("one"), given("two"));
    let mut pins = CardPins::default();
    pins.refuse(&one, &FailureKind::PinIncorrect);
    assert!(pins.refused_by_its_card(&one) && !pins.refused_by_its_card(&two));
    assert_eq!(pins.look(&two.1).err(), Some(FailureKind::PinIncorrect));
    pins.refuse(&two, &FailureKind::PinLocked);
    assert_eq!(pins.refused(&two.1), Some(&FailureKind::PinIncorrect));
    pins.typed(&two.1);
    assert!(pins.refused_by_its_card(&one) && !pins.refused_by_its_card(&two));
  }

  #[test]
  fn a_look_lasts_until_it_is_dropped() {
    let (pin, other) = (Secret::new("111111"), Secret::new("222222"));
    let mut pins = CardPins::default();
    let look = pins.look(&pin).ok().expect("a look");
    let over = pins.looking(&pin).expect("it goes on");
    assert!(!over.is_cancelled() && pins.looking(&other).is_none());
    pins.refuse(&("one".into(), pin.clone()), &FailureKind::PinLocked);
    drop(look);
    assert!(over.is_cancelled() && pins.looking(&pin).is_none());
    assert_eq!(pins.look(&pin).err(), Some(FailureKind::PinLocked));
    assert!(pins.look(&other).is_ok());
  }

  #[test]
  fn only_an_incorrect_pin_stays_refused_when_it_is_typed_again() {
    let (pin, other) = (Secret::new("111111"), Secret::new("222222"));
    let mut pins = CardPins::default();
    let given = |pin: &Secret| ("one".to_owned(), pin.clone());
    for kind in [FailureKind::PinRejected, FailureKind::PinLocked] {
      assert!(pins.refuse(&given(&pin), &kind) && pins.refuse(&given(&other), &kind));
      assert_eq!(pins.refused(&pin), Some(&kind));
      pins.typed(&pin);
      assert_eq!((pins.refused(&pin), pins.refused(&other)), (None, Some(&kind)));
    }
    for kind in [
      FailureKind::PinLocked,
      FailureKind::PinIncorrect,
      FailureKind::PinRejected,
    ] {
      pins.refuse(&given(&pin), &kind);
    }
    pins.typed(&pin);
    assert_eq!(pins.refused(&pin), Some(&FailureKind::PinIncorrect));
  }
}
