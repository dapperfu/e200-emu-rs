//! Communication peripherals: FlexCAN, LINFlexD, DSPI, I2C, eDMA and Ethernet.
//!
//! Each module documents its ports, interrupt lines, DMA lines and clock inputs as constants.

mod regs;

pub mod can;
pub mod dmamux;
pub mod dspi;
pub mod edma;
pub mod enet;
pub mod flexcan;
pub mod i2c;
pub mod linflexd;
