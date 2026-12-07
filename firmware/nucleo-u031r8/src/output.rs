//! TIM6 TRGO → DAC1_CH1 → DMA1 channel 1 через DMAMUX1 request 8.
//!
//! Все регистры принадлежат основному контексту. DMA только читает неизменяемые
//! 'static таблицы из flash и пишет DHR12R1. Адрес/длина меняются после остановки
//! источника запросов и подтверждения EN=0. Прерывания DMA не включаются.
use core::sync::atomic::{compiler_fence, Ordering};
use eadc_generator_core::{SignalOutput, MID_CODE, TABLE_LEN};
use stm32_metapac::{
    bdma::vals::{Dir, Pl, Size},
    dac::vals::Mode,
    timer::vals::Mms,
    DAC1, DMA1, DMAMUX1, RCC, TIM6,
};

#[derive(Clone, Copy, Debug)]
pub enum Fault {
    DmaTransfer,
    DacUnderrun,
}

pub struct DacOutput {
    _private: (),
}

impl DacOutput {
    /// Вызывать ровно один раз после board::init, до запуска SysTick/main loop.
    pub fn init() -> Self {
        RCC.ahbenr().modify(|w| w.set_dma1en(true));
        RCC.apbenr1().modify(|w| {
            w.set_tim6en(true);
            w.set_dac1en(true);
        });
        let _ = RCC.apbenr1().read();
        RCC.apbrstr1().modify(|w| {
            w.set_tim6rst(true);
            w.set_dac1rst(true);
        });
        RCC.apbrstr1().modify(|w| {
            w.set_tim6rst(false);
            w.set_dac1rst(false);
        });

        // ES0603: сначала инициализировать DHR, затем задавать MODE.
        DAC1.dhr12r(0).write(|w| w.set_dhr(MID_CODE));
        DAC1.mcr().modify(|w| w.set_mode(0, Mode::NORMAL_EXT_BUFEN));
        // TSEL=5 соответствует TIM6_TRGO именно на STM32U031.
        DAC1.cr().write(|w| {
            w.set_tsel(0, 5);
            w.set_ten(0, true);
            w.set_en(0, true);
        });
        // tWAKEUP перед первым триггером; factory trimming не меняем.
        cortex_m::asm::delay(super::config::SYSTEM_HZ / 100_000);

        TIM6.psc().write_value(0);
        TIM6.arr().write(|w| w.set_arr(super::config::TIMER_RELOAD));
        DMAMUX1.ccr(0).write(|w| w.set_dmareq_id(8));
        DMA1.ch(0).par().write_value(DAC1.dhr12r(0).as_ptr() as u32);
        Self { _private: () }
    }

    pub fn check(&self) -> Result<(), Fault> {
        if DMA1.isr().read().teif(0) {
            Err(Fault::DmaTransfer)
        } else if DAC1.sr().read().dmaudr(0) {
            Err(Fault::DacUnderrun)
        } else {
            Ok(())
        }
    }

    fn stop(&mut self) {
        TIM6.cr1().modify(|w| w.set_cen(false));
        // Дождаться последнего триггера/DMA перед отключением запросов.
        cortex_m::asm::delay(super::config::SYSTEM_HZ / 100_000);
        DAC1.cr().modify(|w| {
            w.set_dmaen(0, false);
            w.set_ten(0, false);
        });
        DMA1.ch(0).cr().modify(|w| w.set_en(false));
        while DMA1.ch(0).cr().read().en() {}
        cortex_m::asm::dmb();
    }

    pub fn hold_mid(&mut self) {
        self.stop();
        DAC1.dhr12r(0).write(|w| w.set_dhr(MID_CODE));
    }
}

impl SignalOutput for DacOutput {
    type Error = Fault;

    fn select(&mut self, table: &'static [u16; TABLE_LEN]) -> Result<(), Fault> {
        self.check()?;
        self.stop();
        // Ошибка последней передачи не должна затеряться при очистке флагов.
        self.check()?;
        // ES0603: не очищать GIF работающего канала; только конкретные флаги.
        DMA1.ifcr().write(|w| {
            w.set_tcif(0, true);
            w.set_htif(0, true);
            w.set_teif(0, true);
        });
        DMA1.ch(0).mar().write_value(table.as_ptr() as u32);
        DMA1.ch(0).ndtr().write(|w| w.set_ndt(TABLE_LEN as u16));
        DMA1.ch(0).cr().write(|w| {
            w.set_dir(Dir::FROM_MEMORY);
            w.set_circ(true);
            w.set_minc(true);
            w.set_msize(Size::BITS16);
            // RM0503 §15.7: регистры DAC доступны только словами 32 бит.
            // DMA расширяет u16 нулями (§9.4.6), не упаковывая соседние отсчёты.
            w.set_psize(Size::BITS32);
            w.set_pl(Pl::HIGH);
        });
        // UG загружает PSC/ARR и сбрасывает фазу. TEN=0: это не DAC-триггер.
        TIM6.egr().write(|w| w.set_ug(true));
        TIM6.sr().write_value(Default::default());
        TIM6.cr2().write(|w| w.set_mms(Mms::UPDATE));

        // DHR — отсчёт для следующего триггера; DMA после него загружает первый.
        // Последний → первый замыкает период без повторения/пропуска точки.
        DAC1.cr().modify(|w| w.set_ten(0, true));
        DAC1.dhr12r(0).write(|w| w.set_dhr(table[TABLE_LEN - 1]));
        compiler_fence(Ordering::Release);
        cortex_m::asm::dmb();
        DMA1.ch(0).cr().modify(|w| w.set_en(true));
        DAC1.cr().modify(|w| w.set_dmaen(0, true));
        TIM6.cr1().modify(|w| w.set_cen(true));
        Ok(())
    }
}
