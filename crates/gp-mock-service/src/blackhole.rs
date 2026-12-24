use std::net::{Ipv4Addr, SocketAddr};

use tokio::net::{TcpListener, TcpSocket, TcpStream};

/// A loopback address that never answers: a listener with a backlog of 0 whose one queue slot holds a
/// connection nobody accepts, so Linux drops every further SYN and a connect hangs until the caller
/// gives up. Windows refuses it after about 2 s, within the time a ping takes at most. It needs no network
/// and no routing, and stays silent while the value lives. Scenario 7 takes it as `GW3`.
pub struct Blackhole {
  address: SocketAddr,
  _listener: TcpListener,
  _queued: TcpStream,
}

impl Blackhole {
  pub async fn bind() -> std::io::Result<Self> {
    let socket = TcpSocket::new_v4()?;
    socket.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    let listener = socket.listen(0)?;
    let address = listener.local_addr()?;
    let queued = TcpStream::connect(address).await?;
    Ok(Self {
      address,
      _listener: listener,
      _queued: queued,
    })
  }

  pub fn address(&self) -> SocketAddr {
    self.address
  }
}
