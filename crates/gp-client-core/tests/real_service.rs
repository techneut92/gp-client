//! Core against a real service, a real adapter and the test gateway of the backend. An administrator
//! starts the service, this test runs as a normal user, and nothing of the network outside 198.18.0.0/15 changes:
//!
//! `gpservice --console --pipe gp-dev --state <folder>`, and for each gateway `serve --sign-in --to <file>`
//!
//! `GP_SERVICE_PIPE=gp-dev GP_SERVICE_GATEWAYS=127.0.0.1:<port>,127.0.0.1:<port>`
//!
//! with the second gateway started with `--suite none`. After `gpservice install --test` the pipe has the name of that
//! service, and it gets the check of a release build.
#![cfg(windows)]

#[path = "session_harness.rs"]
mod harness;

use gp_client_core::identity::{AuthMethod, Identity};
use gp_client_core::protocol::TunnelTransport;
use harness::{Session, identity, isolated};

#[test]
#[ignore = "needs a service, see above"]
fn two_tunnels_of_a_real_service() {
  isolated("two_tunnels_of_a_real_service", None, || async {
    let gateways = std::env::var("GP_SERVICE_GATEWAYS").expect("GP_SERVICE_GATEWAYS names the two gateways");
    let mut s = Session::with_mock_elsewhere().await;
    for (gateway, transport) in gateways.split(',').zip([TunnelTransport::Esp, TunnelTransport::Tls]) {
      s.save(Identity {
        portal: gateway.into(),
        as_gateway: true,
        ignore_tls_errors: true,
        hip: true,
        ..identity(AuthMethod::Password)
      })
      .await;
      s.connect_and_wait().await;
      s.until("the transport", |c| {
        c.connected.as_ref().is_some_and(|info| info.transport == transport)
      })
      .await;

      let ping = tokio::process::Command::new("ping")
        .args(["-n", "4", "198.18.0.9"])
        .output();
      let said = String::from_utf8_lossy(&ping.await.unwrap().stdout).into_owned();
      // The same in each language of Windows.
      assert_eq!(said.matches("TTL=").count(), 4, "{said}");
      s.core.set_details_open(true);
      s.until("statistics", |c| {
        c.statistics.as_ref().is_some_and(|counted| counted.rx_bytes > 0)
      })
      .await;
      s.core.set_details_open(false);
      s.disconnect_and_wait().await;
    }
  });
}
