//! The network adapters of other programs that Wintun can remove or stop when a tunnel starts. `wintun.h` does not say
//! so, the source of version 0.14.1 does (`adapter.c` and `driver.c`):
//! - when its DLL is loaded, it removes each network device below `ROOT\NET` with the hardware ID `Wintun`. Its first
//!   versions made theirs there, and some programs still do;
//! - after it made or closed an adapter, it removes each adapter of Wintun that is disabled or has a problem;
//! - when Windows has an older driver of Wintun, it stops every adapter that is present to replace that.
//!
//! It also removes what is left in the registry of an adapter that is gone, which nobody misses. Nothing here changes a
//! device, and none of it takes the rights of an administrator.

use crate::session::snapshot::OtherAdapter;

#[cfg(windows)]
#[path = "adapters/devices.rs"]
mod devices;

/// How Windows calls the kind of our adapter: that of the service, with "Tunnel" behind it.
const OURS: &str = "GP Client Tunnel";
const HARDWARE: &str = "Wintun";
/// The driver in the DLL that the installer brings: of 13 October 2021, as Windows counts time.
const DRIVER: Driver = Driver {
  date: 132_785_568_000_000_000,
  version: [0, 14, 0, 0],
};

/// In the order in which Wintun compares them: first by date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Driver {
  date: u64,
  version: [u16; 4],
}

/// A device that is present.
#[derive(Debug, Clone)]
struct Device {
  /// Its instance ID.
  id: String,
  hardware: Vec<String>,
  /// What Windows calls its kind.
  kinds: Vec<String>,
  /// The name of its network connection.
  connection: Option<String>,
  /// It is disabled, or does not work.
  problem: bool,
  driver: Option<Driver>,
}

impl From<Device> for OtherAdapter {
  fn from(device: Device) -> Self {
    let name = device.connection.or_else(|| device.kinds.into_iter().next());
    Self {
      name: name.unwrap_or_else(|| device.id.clone()),
      id: device.id,
    }
  }
}

/// The adapters of others that a tunnel can hit now. Blocks.
#[cfg(windows)]
pub(crate) fn at_risk() -> Vec<OtherAdapter> {
  hit(devices::below(r"ROOT\NET"), devices::below(r"SWD\Wintun"))
}

/// `first` are the devices where the first versions of Wintun made theirs, `current` those of the later ones.
fn hit(first: Vec<Device>, current: Vec<Device>) -> Vec<OtherAdapter> {
  let first = first
    .into_iter()
    .filter(|device| device.hardware.iter().any(|id| id.eq_ignore_ascii_case(HARDWARE)));
  let others: Vec<Device> = current
    .into_iter()
    .filter(|device| !device.kinds.iter().any(|kind| kind.starts_with(OURS)))
    .collect();
  let replaced = others
    .iter()
    .any(|device| device.driver.is_some_and(|driver| driver < DRIVER));
  let others = others.into_iter().filter(|device| replaced || device.problem);
  first.chain(others).map(OtherAdapter::from).collect()
}

/// `0.14.0.0` as four numbers.
fn version(text: &str) -> Option<[u16; 4]> {
  let mut parts = text.split('.').map(|part| part.parse().ok());
  let version = [parts.next()??, parts.next()??, parts.next()??, parts.next()??];
  parts.next().is_none().then_some(version)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn device(name: &str) -> Device {
    Device {
      id: format!(r"SWD\Wintun\{{{name}}}"),
      hardware: vec!["Wintun".into()],
      kinds: vec![format!("{name} Tunnel")],
      connection: Some(name.into()),
      problem: false,
      driver: Some(DRIVER),
    }
  }

  fn names(first: &[Device], current: &[Device]) -> Vec<String> {
    let hit = hit(first.to_vec(), current.to_vec());
    hit.into_iter().map(|adapter| adapter.name).collect()
  }

  #[test]
  fn an_adapter_of_the_first_versions_is_removed_whatever_its_state() {
    let old = |hardware: &[&str]| Device {
      id: r"ROOT\NET\0000".into(),
      hardware: hardware.iter().map(|id| (*id).to_owned()).collect(),
      ..device("Example")
    };
    assert_eq!(names(&[old(&["Wintun"])], &[]), ["Example"]);
    assert_eq!(names(&[old(&["root\\example", "wintun"])], &[]), ["Example"]);
    assert_eq!(names(&[old(&["tap0901"]), old(&["Wintun2"]), old(&[])], &[]), [""; 0]);
  }

  #[test]
  fn an_adapter_that_works_with_this_driver_or_a_newer_one_stays() {
    let newer = Device {
      driver: Some(Driver {
        date: DRIVER.date + 1,
        version: [0, 9, 0, 0],
      }),
      ..device("Newer")
    };
    let unknown = Device {
      driver: None,
      ..device("Unknown")
    };
    assert_eq!(names(&[], &[device("Same"), newer, unknown]), [""; 0]);
  }

  #[test]
  fn one_that_is_disabled_or_broken_is_removed_alone() {
    let disabled = Device {
      problem: true,
      ..device("Disabled")
    };
    assert_eq!(names(&[], &[device("Works"), disabled]), ["Disabled"]);
  }

  #[test]
  fn an_older_driver_stops_every_adapter_of_others() {
    let older = |date, version| Device {
      driver: Some(Driver { date, version }),
      ..device("Older")
    };
    for older in [older(DRIVER.date - 1, [0, 15, 0, 0]), older(DRIVER.date, [0, 13, 9, 9])] {
      assert_eq!(names(&[], &[device("Same"), older]), ["Same", "Older"]);
    }
  }

  #[test]
  fn our_own_adapter_is_not_that_of_another() {
    let ours = Device {
      problem: true,
      driver: Some(Driver {
        date: 0,
        version: [0; 4],
      }),
      ..device("GP Client")
    };
    let numbered = Device {
      kinds: vec!["Wintun Userspace Tunnel".into(), "GP Client Tunnel #2".into()],
      ..ours.clone()
    };
    assert_eq!(names(&[], &[ours, numbered, device("Same")]), [""; 0]);
  }

  #[test]
  fn an_adapter_has_the_best_name_that_there_is() {
    let nameless = Device {
      connection: None,
      problem: true,
      ..device("Example")
    };
    let bare = Device {
      kinds: Vec::new(),
      ..nameless.clone()
    };
    assert_eq!(
      names(&[], &[nameless, bare]),
      ["Example Tunnel", r"SWD\Wintun\{Example}"]
    );
  }

  #[test]
  fn a_version_is_four_numbers() {
    assert_eq!(version("0.14.0.0"), Some([0, 14, 0, 0]));
    for text in ["", "0.14", "0.14.0.0.1", "0.14.0.x", "0.14.0.70000"] {
      assert_eq!(version(text), None, "{text}");
    }
  }
}
