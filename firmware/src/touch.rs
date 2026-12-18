//! The touch screen: a GT911 on the shared I2C bus, polled.

use embassy_time::{Duration, Timer};
use embedded_graphics::prelude::Point;
use embedded_hal::i2c::I2c;
use esp_hal::gpio::{Flex, Level, Output, OutputConfig, OutputPin, Pin};
use ferrovelo_core::framebuffer::{HEIGHT, WIDTH};
use ferrovelo_drivers::gt911::{self, Gt911};
use log::{info, warn};

pub struct Touch<I2C> {
    chip: Gt911<I2C>,
    /// The chip reports landscape coordinates, like the panel.
    landscape: bool,
    _rst: Output<'static>,
    _int: Flex<'static>,
}

impl<I2C: I2c> Touch<I2C> {
    /// Resets the controller and checks that it answers; `None` if no
    /// GT911 does.
    pub async fn new(
        i2c: I2C,
        rst: impl OutputPin + 'static,
        int: impl Pin + 'static,
    ) -> Option<Self> {
        // Reset with INT held low, which selects 0x5D; keep INT low a while
        // after reset, then let the chip drive it.
        let mut rst = Output::new(rst, Level::Low, OutputConfig::default());
        let mut int = Flex::new(int);
        int.set_low();
        int.set_output_enable(true);
        Timer::after(Duration::from_millis(10)).await;
        rst.set_high();
        Timer::after(Duration::from_millis(60)).await;
        int.set_output_enable(false);
        int.set_input_enable(true);
        Timer::after(Duration::from_millis(50)).await;

        let mut chip = Gt911::new(i2c, gt911::ADDRESS);
        let id = match chip.product_id() {
            Ok(id) => id,
            Err(_) => {
                chip.set_address(gt911::ADDRESS_ALT);
                match chip.product_id() {
                    Ok(id) => id,
                    Err(e) => {
                        warn!("touch: no GT911 ({e:?})");
                        return None;
                    }
                }
            }
        };
        let (x, y) = chip.resolution().unwrap_or((WIDTH as u16, HEIGHT as u16));
        info!(
            "touch: GT{} at {} x {}",
            core::str::from_utf8(&id[..3]).unwrap_or("?"),
            x,
            y
        );
        Some(Touch {
            chip,
            landscape: x >= y,
            _rst: rst,
            _int: int,
        })
    }

    /// Where the screen is touched, in portrait coordinates (540 × 960,
    /// see `Rotation::Portrait`).
    pub fn at(&mut self) -> Option<Point> {
        let t = self.chip.touch().ok().flatten()?;
        let (x, y) = (t.x as i32, t.y as i32);
        Some(if self.landscape {
            // Portrait (x, y) is native (y, HEIGHT - 1 - x).
            Point::new(HEIGHT as i32 - 1 - y, x)
        } else {
            Point::new(x, y)
        })
    }
}
