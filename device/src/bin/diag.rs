//! I2C の線（SDA=GPIO12, SCL=GPIO11）が、どのくらいの強さで 0V に引かれているかを測る
#![no_std]
#![no_main]
use esp_backtrace as _;
use esp_hal::analog::adc::{Adc, AdcConfig, Attenuation};
use esp_hal::delay::Delay;
use esp_hal::gpio::{DriveStrength, Flex, InputConfig, OutputConfig, Pull};
use esp_println::println;
esp_bootloader_esp_idf::esp_app_desc!();

fn probe(name: &str, f: &mut Flex<'_>) {
    let d = Delay::new();
    f.set_input_enable(true);
    for (n, p) in [("上", Pull::Up), ("下", Pull::Down)] {
        f.set_output_enable(false);
        f.apply_input_config(&InputConfig::default().with_pull(p));
        d.delay_millis(5);
        println!("{} 内蔵の引き{}(約45k) -> {}", name, n, f.is_high() as u8);
    }
    f.apply_input_config(&InputConfig::default().with_pull(Pull::None));
    f.apply_output_config(&OutputConfig::default().with_drive_strength(DriveStrength::_5mA));
    f.set_high();
    f.set_output_enable(true);
    d.delay_micros(200);
    let hi = f.is_high();
    f.set_output_enable(false);
    let mut us = 0;
    while f.is_high() && us < 2000 { d.delay_micros(1); us += 1; }
    println!("{} 5mA で 200us 押し上げ -> {}、放してから落ちるまで {} us", name, hi as u8, us);
}

#[esp_hal::main]
fn main() -> ! {
    let mut p = esp_hal::init(esp_hal::Config::default());
    let d = Delay::new();
    let why = esp_hal::system::reset_reason();
    loop {
        println!("--- 起動の理由 {:?}", why);
        probe("SDA", &mut Flex::new(p.GPIO12.reborrow()));
        probe("SCL", &mut Flex::new(p.GPIO11.reborrow()));
        probe("比較 G17", &mut Flex::new(p.GPIO17.reborrow()));
        {
            let mut c = AdcConfig::new();
            let mut a = c.enable_pin(p.GPIO12.reborrow(), Attenuation::_11dB);
            let mut b = c.enable_pin(p.GPIO11.reborrow(), Attenuation::_11dB);
            let mut adc = Adc::new(p.ADC2.reborrow(), c).unwrap();
            let (mut x, mut y) = (0u32, 0u32);
            for _ in 0..16 {
                x += loop { if let Ok(v) = adc.read_oneshot(&mut a) { break v as u32 } };
                y += loop { if let Ok(v) = adc.read_oneshot(&mut b) { break v as u32 } };
            }
            println!("電圧(4095=約3.1V) SDA {} SCL {}", x / 16, y / 16);
        }
        {
            use esp_hal::i2c::master::{Config, I2c};
            use esp_hal::time::Rate;
            let mut i = I2c::new(p.I2C1.reborrow(), Config::default().with_frequency(Rate::from_khz(100))).unwrap()
                .with_sda(p.GPIO12.reborrow()).with_scl(p.GPIO11.reborrow());
            for r in [0x00u8, 0x01, 0x20, 0x21, 0x22, 0x23, 0x80, 0x82, 0x84, 0x90, 0xA4] {
                let mut b = [0u8];
                match i.write_read(0x34u8, &[r], &mut b) {
                    Ok(_) => println!("PMIC {:02x} = {:02x} ({:08b})", r, b[0], b[0]),
                    Err(e) => println!("PMIC {:02x} {:?}", r, e),
                }
            }
            for a in 0x08..0x78u8 {
                let mut b = [0u8];
                if i.write_read(a, &[0], &mut b).is_ok() { println!("応答 {:02x}", a); }
            }
        }
        d.delay_millis(4000);
    }
}
