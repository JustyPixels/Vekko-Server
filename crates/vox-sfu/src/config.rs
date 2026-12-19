use std::net::{IpAddr, Ipv4Addr, SocketAddr};

#[derive(Debug, Clone)]
pub struct VekkoSfuConfig {
    pub udp_bind_addr: SocketAddr,
    pub public_ip: Option<IpAddr>,
    pub max_peers_per_room: usize,
    pub max_rooms: usize,
}

impl Default for VekkoSfuConfig {
    fn default() -> Self {
        Self {
            udp_bind_addr: SocketAddr::from((Ipv4Addr::UNSPECIFIED, 7884)),
            public_ip: None,
            max_peers_per_room: 50,
            max_rooms: 256,
        }
    }
}
