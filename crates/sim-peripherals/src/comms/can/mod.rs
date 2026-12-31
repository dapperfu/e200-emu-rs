//! Controller Area Network: frames, a frame-level bus, and a bit-level engine and bus.

mod bus;
mod engine;
mod frame;
mod wire;

pub use bus::{CanBus, CanFault, CanIndication, CanObservation, CanRequest, Delivery};
pub use engine::{BitEngine, BitTiming, EngineEvent, EngineMode, EngineTimer};
pub(super) use frame::INTERMISSION_BITS;
pub use frame::{CanError, CanFrame, Confinement, crc15, stuff};
pub use wire::{CanWire, Transceiver};
