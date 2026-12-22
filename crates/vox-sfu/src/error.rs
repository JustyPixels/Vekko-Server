use thiserror::Error;

#[derive(Debug, Error)]
pub enum SfuError {
    #[error("maximum room limit ({0}) reached")]
    MaxRoomsReached(usize),
    #[error("room '{0}' is at capacity ({1} peers)")]
    RoomFull(String, usize),
    #[error("peer {0} is not present in room '{1}'")]
    PeerNotFound(uuid::Uuid, String),
    #[error("room '{0}' was not found")]
    RoomNotFound(String),
    #[error("invalid SDP offer: {0}")]
    InvalidSdpOffer(String),
    #[error("WebRTC engine error: {0}")]
    Rtc(String),
}
