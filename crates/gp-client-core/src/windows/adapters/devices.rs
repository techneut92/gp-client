//! What Windows says of the devices of Wintun. This only reads.

use std::ptr::null_mut;

use windows_registry::LOCAL_MACHINE;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
  CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status,
  CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CONFIGRET,
  CR_BUFFER_SMALL, CR_NO_SUCH_DEVNODE, CR_NO_SUCH_REGISTRY_KEY, CR_NO_SUCH_VALUE, CR_SUCCESS, DN_HAS_PROBLEM,
};
use windows_sys::Win32::Devices::Properties::{
  DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_Driver, DEVPKEY_Device_DriverDate, DEVPKEY_Device_DriverVersion,
  DEVPKEY_Device_FriendlyName, DEVPKEY_Device_HardwareIds,
};
use windows_sys::Win32::Foundation::DEVPROPKEY;

use super::{Device, Driver, version};
use crate::single_instance::wide;

const CONTROL: &str = r"SYSTEM\CurrentControlSet\Control";
/// The class of network adapters.
const NETWORK: &str = "{4D36E972-E325-11CE-BFC1-08002BE10318}";

/// The devices below `enumerator` that are present.
pub(super) fn below(enumerator: &str) -> Vec<Device> {
  match instances(enumerator) {
    Ok(ids) => ids.into_iter().filter_map(device).collect(),
    // Nothing was ever made there.
    Err(CR_NO_SUCH_VALUE | CR_NO_SUCH_DEVNODE | CR_NO_SUCH_REGISTRY_KEY) => Vec::new(),
    Err(code) => {
      tracing::warn!("unknown which network adapters are below {enumerator}: CONFIGRET {code}");
      Vec::new()
    }
  }
}

fn done(code: CONFIGRET) -> Result<(), CONFIGRET> {
  if code == CR_SUCCESS { Ok(()) } else { Err(code) }
}

#[expect(unsafe_code, reason = "the configuration manager")]
fn instances(enumerator: &str) -> Result<Vec<String>, CONFIGRET> {
  let below = wide(enumerator);
  let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
  let mut length = 0;
  // SAFETY: a text that ends in a zero, and a number for the answer.
  done(unsafe { CM_Get_Device_ID_List_SizeW(&raw mut length, below.as_ptr(), flags) })?;
  // With room for one that comes in between.
  let mut ids = vec![0; length as usize + 512];
  // SAFETY: as above, and the buffer has the length that it says.
  done(unsafe { CM_Get_Device_ID_ListW(below.as_ptr(), ids.as_mut_ptr(), ids.len() as u32, flags) })?;
  Ok(texts(&ids))
}

/// `None` for a device that went in between.
#[expect(unsafe_code, reason = "the configuration manager")]
fn device(id: String) -> Option<Device> {
  let (mut node, mut status, mut problem) = (0, 0, 0);
  let name = wide(&id);
  // SAFETY: a text that ends in a zero, and a number for the answer.
  done(unsafe { CM_Locate_DevNodeW(&raw mut node, name.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }).ok()?;
  // SAFETY: two numbers for the answer.
  done(unsafe { CM_Get_DevNode_Status(&raw mut status, &raw mut problem, node, 0) }).ok()?;
  let all = |key| property(node, key).map(|value| texts(&value)).unwrap_or_default();
  let one = |key| all(key).into_iter().next();
  Some(Device {
    hardware: all(&DEVPKEY_Device_HardwareIds),
    kinds: [&DEVPKEY_Device_FriendlyName, &DEVPKEY_Device_DeviceDesc]
      .into_iter()
      .filter_map(one)
      .collect(),
    connection: one(&DEVPKEY_Device_Driver).and_then(|driver| connection(&driver)),
    problem: status & DN_HAS_PROBLEM != 0,
    driver: property(node, &DEVPKEY_Device_DriverDate)
      .zip(one(&DEVPKEY_Device_DriverVersion))
      .and_then(|(date, text)| {
        Some(Driver {
          // A FILETIME, the lowest part first.
          date: date.iter().rev().fold(0, |date, part| date << 16 | u64::from(*part)),
          version: version(&text)?,
        })
      }),
    id,
  })
}

#[expect(unsafe_code, reason = "the configuration manager")]
fn property(node: u32, key: &DEVPROPKEY) -> Option<Vec<u16>> {
  let (mut kind, mut size) = (0, 0);
  // SAFETY: without a buffer the call gives the size of the value.
  let sized = unsafe { CM_Get_DevNode_PropertyW(node, key, &raw mut kind, null_mut(), &raw mut size, 0) };
  if sized != CR_BUFFER_SMALL {
    return None;
  }
  let mut value = vec![0_u16; (size as usize).div_ceil(size_of::<u16>())];
  // SAFETY: the buffer has room for that size.
  let read = unsafe {
    let buffer = value.as_mut_ptr().cast();
    CM_Get_DevNode_PropertyW(node, key, &raw mut kind, buffer, &raw mut size, 0)
  };
  (read == CR_SUCCESS).then_some(value)
}

/// The name of the network connection, as the settings of Windows show it. `driver` is the key of the driver below
/// `Control\Class`.
fn connection(driver: &str) -> Option<String> {
  let read = |key: String, value: &str| LOCAL_MACHINE.open(key).ok()?.get_string(value).ok();
  let interface = read(format!(r"{CONTROL}\Class\{driver}"), "NetCfgInstanceId")?;
  read(format!(r"{CONTROL}\Network\{NETWORK}\{interface}\Connection"), "Name")
}

/// The texts in a list where each ends in a zero.
fn texts(list: &[u16]) -> Vec<String> {
  list
    .split(|unit| *unit == 0)
    .filter(|text| !text.is_empty())
    .map(String::from_utf16_lossy)
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The first and the last day of this century, as Windows counts time.
  const CENTURY: std::ops::Range<u64> = 125_911_584_000_000_000..157_469_184_000_000_000;

  /// Every Windows has devices below `ROOT`, and this only reads them.
  #[test]
  fn a_device_is_read_with_its_driver() {
    let found = below("ROOT");
    let whole = |device: &Device| {
      let dated = device.driver.is_some_and(|driver| CENTURY.contains(&driver.date));
      dated && !device.hardware.is_empty() && !device.kinds.is_empty()
    };
    assert!(found.iter().any(whole), "{found:?}");
  }

  #[test]
  fn a_list_of_texts_ends_with_an_empty_one() {
    let list: Vec<u16> = "one\0two\0\0\0".encode_utf16().collect();
    assert_eq!(texts(&list), ["one", "two"]);
    assert_eq!(texts(&[0, 0]), [""; 0]);
  }
}
