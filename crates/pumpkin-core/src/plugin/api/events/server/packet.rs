use bytes::Bytes;
use pumpkin_macros::{Event, cancellable};
use pumpkin_protocol::ConnectionState;
use pumpkin_util::version::{BedrockMinecraftVersion, JavaMinecraftVersion};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::entity::player::Player;

static MONOTONIC_EPOCH: OnceLock<Instant> = OnceLock::new();

#[must_use]
pub fn monotonic_nanos_since_epoch(t: Instant) -> u64 {
    let epoch = *MONOTONIC_EPOCH.get_or_init(Instant::now);
    t.saturating_duration_since(epoch)
        .as_nanos()
        .min(u128::from(u64::MAX)) as u64
}

#[must_use]
pub fn monotonic_nanos_now() -> u64 {
    monotonic_nanos_since_epoch(Instant::now())
}

#[cancellable]
#[derive(Event, Clone)]
#[event(writeback = "selective")]
pub struct PacketReceivedEvent {
    pub player: Arc<Player>,
    #[event(writable)]
    pub packet_id: i32,
    #[event(writable)]
    pub payload: Bytes,
    /// Monotonic timestamp (nanoseconds since server monotonic epoch) recorded
    /// when this packet arrived from the network socket, before queueing.
    #[event(extension = "packet-received-meta")]
    pub received_at_nanos: u64,
}

impl PacketReceivedEvent {
    pub const fn new(player: Arc<Player>, packet_id: i32, payload: Bytes) -> Self {
        Self::new_with_timestamp(player, packet_id, payload, 0)
    }

    pub const fn new_with_timestamp(
        player: Arc<Player>,
        packet_id: i32,
        payload: Bytes,
        received_at_nanos: u64,
    ) -> Self {
        Self {
            player,
            packet_id,
            payload,
            received_at_nanos,
            cancelled: false,
        }
    }
}

#[cancellable]
#[derive(Event, Clone)]
#[event(writeback = "selective")]
pub struct PacketSentEvent {
    pub player: Arc<Player>,
    #[event(writable)]
    pub packet_id: i32,
    #[event(writable)]
    pub payload: Bytes,
    pub packet: Arc<dyn std::any::Any + Send + Sync>,
    /// Sent right after this packet, even when it is cancelled.
    #[event(writable)]
    pub extra_packets: Vec<(i32, Bytes)>,
    /// Sent right before this packet (e.g. transaction ping sandwich), even when cancelled.
    #[event(extension = "packet-sent-pre")]
    pub pre_packets: Vec<(i32, Bytes)>,
}

impl PacketSentEvent {
    pub fn new(
        player: Arc<Player>,
        packet_id: i32,
        payload: Bytes,
        packet: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self {
            player,
            packet_id,
            payload,
            packet,
            extra_packets: Vec::new(),
            pre_packets: Vec::new(),
            cancelled: false,
        }
    }

    /// For already serialized packets. `packet` is a placeholder (WIT needs one).
    pub fn new_raw(player: Arc<Player>, packet_id: i32, payload: Bytes) -> Self {
        struct RawPacket;
        Self::new(player, packet_id, payload, Arc::new(RawPacket))
    }
}

/// A Java packet from a client below `CURRENT_MC_VERSION` before play, in the client's format.
#[cancellable]
#[derive(Event, Clone)]
#[event(writeback = "selective")]
pub struct JavaConnectionPacketReceivedEvent {
    pub connection_id: u64,
    pub version: JavaMinecraftVersion,
    pub state: ConnectionState,
    #[event(writable)]
    pub packet_id: i32,
    #[event(writable)]
    pub payload: Bytes,
}

impl JavaConnectionPacketReceivedEvent {
    pub const fn new(
        connection_id: u64,
        version: JavaMinecraftVersion,
        state: ConnectionState,
        packet_id: i32,
        payload: Bytes,
    ) -> Self {
        Self {
            connection_id,
            version,
            state,
            packet_id,
            payload,
            cancelled: false,
        }
    }
}

/// A Java packet to a client below `CURRENT_MC_VERSION` before play, in the current format.
/// The login encryption request and response are in the 26.3 format, which has the RSA fields.
#[cancellable]
#[derive(Event, Clone)]
#[event(writeback = "selective")]
pub struct JavaConnectionPacketSentEvent {
    pub connection_id: u64,
    pub version: JavaMinecraftVersion,
    pub state: ConnectionState,
    #[event(writable)]
    pub packet_id: i32,
    #[event(writable)]
    pub payload: Bytes,
    #[event(writable)]
    pub extra_packets: Vec<(i32, Bytes)>,
}

impl JavaConnectionPacketSentEvent {
    pub const fn new(
        connection_id: u64,
        version: JavaMinecraftVersion,
        state: ConnectionState,
        packet_id: i32,
        payload: Bytes,
    ) -> Self {
        Self {
            connection_id,
            version,
            state,
            packet_id,
            payload,
            extra_packets: Vec::new(),
            cancelled: false,
        }
    }
}

/// A Bedrock packet from a client on a non-current protocol before play, in the client's format.
#[cancellable]
#[derive(Event, Clone)]
#[event(writeback = "selective")]
pub struct BedrockConnectionPacketReceivedEvent {
    pub connection_id: u64,
    pub protocol_version: u32,
    pub version: BedrockMinecraftVersion,
    #[event(writable)]
    pub packet_id: i32,
    #[event(writable)]
    pub payload: Bytes,
}

impl BedrockConnectionPacketReceivedEvent {
    pub const fn new(
        connection_id: u64,
        protocol_version: u32,
        version: BedrockMinecraftVersion,
        packet_id: i32,
        payload: Bytes,
    ) -> Self {
        Self {
            connection_id,
            protocol_version,
            version,
            packet_id,
            payload,
            cancelled: false,
        }
    }
}

/// A Bedrock packet to a client on a non-current protocol before play, in the current server format.
#[cancellable]
#[derive(Event, Clone)]
#[event(writeback = "selective")]
pub struct BedrockConnectionPacketSentEvent {
    pub connection_id: u64,
    pub protocol_version: u32,
    pub version: BedrockMinecraftVersion,
    #[event(writable)]
    pub packet_id: i32,
    #[event(writable)]
    pub payload: Bytes,
    #[event(writable)]
    pub extra_packets: Vec<(i32, Bytes)>,
}

impl BedrockConnectionPacketSentEvent {
    pub const fn new(
        connection_id: u64,
        protocol_version: u32,
        version: BedrockMinecraftVersion,
        packet_id: i32,
        payload: Bytes,
    ) -> Self {
        Self {
            connection_id,
            protocol_version,
            version,
            packet_id,
            payload,
            extra_packets: Vec::new(),
            cancelled: false,
        }
    }
}
