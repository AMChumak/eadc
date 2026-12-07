//! Только основной контекст владеет RCC/GPIO. SysTick их не трогает.
use stm32_metapac::{
    gpio::vals::{Idr, Moder, Pupdr},
    rcc::vals::{Hpre, Ppre, Sw},
    FLASH, GPIOA, GPIOC, RCC,
};

pub fn init() {
    // Дополнительный wait state выставляется до выбора частоты SYSCLK.
    FLASH.acr().modify(|w| w.set_latency(1));
    while FLASH.acr().read().latency() != 1 {}
    RCC.cr().modify(|w| w.set_hsion(true));
    while !RCC.cr().read().hsirdy() {}
    RCC.cfgr().modify(|w| {
        w.set_hpre(Hpre::DIV1);
        w.set_ppre(Ppre::DIV1);
        w.set_sw(Sw::HSI);
    });
    while RCC.cfgr().read().sws() != Sw::HSI {}

    RCC.gpioenr().modify(|w| {
        w.set_gpioaen(true);
        w.set_gpiocen(true);
    });
    let _ = RCC.gpioenr().read(); // Завершить включение тактирования до GPIO.
    GPIOA.pupdr().modify(|w| w.set_pupdr(4, Pupdr::FLOATING));
    GPIOA.bsrr().write(|w| w.set_br(5, true));
    GPIOA.moder().modify(|w| {
        w.set_moder(4, Moder::ANALOG); // DAC1_OUT1 = PA4 = Arduino A2.
        w.set_moder(5, Moder::OUTPUT); // LD4, активный высокий уровень.
    });
    // UM3256: B1 притягивает PC13 к земле. Внутренняя pull-up обязательна.
    GPIOC.pupdr().modify(|w| w.set_pupdr(13, Pupdr::PULL_UP));
    GPIOC.moder().modify(|w| w.set_moder(13, Moder::INPUT));
    // Дать слабой подтяжке установить уровень до первого чтения кнопки.
    cortex_m::asm::delay(super::config::SYSTEM_HZ / 1000);
}

pub fn button_pressed() -> bool {
    GPIOC.idr().read().idr(13) == Idr::LOW
}

pub fn set_led(on: bool) {
    GPIOA.bsrr().write(|w| {
        if on {
            w.set_bs(5, true);
        } else {
            w.set_br(5, true);
        }
    });
}
