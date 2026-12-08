# Прямой USB CDC-отправитель RP2040

Отдельная прошивка для измерения передачи, **без ADC, DSP, DMA, очередей и второго
ядра**. Аналоговый источник и соединение с Nucleo не нужны. Основная ADC-прошивка
остаётся в `../rp2040` и собирается независимо.

Один заранее заполненный SRAM-буфер 4096 байт повторяется без ограничения скорости.
CRC payload вычисляется один раз при старте. Каждый блок получает 128-байтный
заголовок: nonce сеанса, sequence, смещение payload, время устройства, настройки,
commit/dirty прошивки и статистику отправителя. CRC заголовка пересчитывается.
Размер кадра 4224 = 66 × 64 байта; прикладной блок не равен одному USB-пакету.
Полезная доля кадра 4096/4224 ≈ 96,97%; приёмник отдельно считает payload и CDC.

Работает одно ядро на 125 МГц, активный polling. Запрос `write` до 4096 байт,
обрабатываются частичные записи и `WouldBlock`. Данные не отбрасываются при
противодавлении; скорость определяется тем, как быстро освобождаются CDC-буферы.
При fatal error отправка прекращается до нового START. Логов в CDC нет.

## Сборка

Из этого каталога (важно для `.cargo/config.toml`):

```sh
cargo build --release --locked
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-sender usb-bench-tx128.uf2
cargo build --release --locked --features tx-4096
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-sender usb-bench-tx4096.uf2
```

По умолчанию TX-буфер CDC 128 байт, как в ADC-baseline. Feature `tx-64`,
`tx-256`, `tx-1024` или `tx-4096` меняет **только** его размер на указанное
число байт; одновременно включать несколько `tx-*` нельзя. RX во всех
вариантах 128 байт. Для серии с промежуточными размерами собрать по очереди:

```sh
cargo build --release --locked --bin eadc-usb-sender --features tx-64
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-sender usb-bench-tx64.uf2
cargo build --release --locked --bin eadc-usb-sender --features tx-256
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-sender usb-bench-tx256.uf2
cargo build --release --locked --bin eadc-usb-sender --features tx-1024
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-sender usb-bench-tx1024.uf2
cargo build --release --locked --bin eadc-usb-sender
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-sender usb-bench-tx128-current.uf2
cargo build --release --locked --bin eadc-usb-sender --features tx-4096
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-sender usb-bench-tx4096-current.uf2
```

После каждого `cargo build` сразу копировать соответствующий ELF в UF2:
следующая сборка заменяет файл `eadc-usb-sender` в `target`.
После первых аппаратных прогонов добавлен отдельный вариант `tx-4096,chunk-64`:
TX-буфер остаётся 4096 байт, но запрос `write` ограничен 64 байтами.
Он проверяет гипотезу о стоимости сдвига буфера внутри `usbd-serial`;
текущие результаты TX128 и TX4096 с запросом 4096 байт сохранены отдельно.

```sh
cargo build --release --locked --features tx-4096,chunk-64
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-sender usb-bench-tx4096-chunk64.uf2
```
Зависимости и toolchain закреплены. Плата YD-RP2040, кварц 12 МГц, generic SPI boot2;
лимит образа 2 MiB. Это настройки уже использованного стенда, не определение flash ID.

Зажать BOOT при подключении USB, отпустить, скопировать выбранный UF2 на RPI-RP2.
Это заменит ADC-прошивку. Для возврата скопировать UF2, собранный из `../rp2040`.
Устройство называется **EADC USB CDC Bench**, VID:PID 1209:0001,
serial EADC-BENCH-001. Браузерный ADC-анализатор этот протокол не декодирует.

После DTR устройство ждёт `EADCGO1\n` + `u32` nonce в little endian, затем
передаёт поток с этим nonce. Падение DTR останавливает отправку. Следующий START
запускает новый сеанс. Прогрев на хосте исключает старые/частичные данные при старте.
Команда `EADCBOOT` возвращает устройство в ROM BOOTSEL для смены прошивки;
приёмник предоставляет `boot --port PORT`. Срабатывает только при configured + DTR.

Приёмник, артефакты и методика — [apps/usb-bench](../../apps/usb-bench/README.md).
Формат заголовка и проверки — [протокол](../../docs/usb-bench-protocol.md).

## Отдельная прошивка vendor bulk для WebUSB

Этот вариант использует тот же источник, формат кадров, nonce и CRC, но
собственный USB-интерфейс класса `0xff` с bulk IN и bulk OUT по 64 байта.
Нет CDC-очереди и порта `/dev/ttyACM*`. Отправка начинается по START на bulk OUT;
`EADCSTOP` останавливает её, `EADCBOOT` переводит плату в ROM BOOTSEL.
Заголовок сообщает `tx_buffer=64` — размер одного endpoint-буфера.

Из этого каталога:

```sh
cargo build --release --locked --bin eadc-usb-vendor
elf2uf2-rs target/thumbv6m-none-eabi/release/eadc-usb-vendor usb-bench-vendor.uf2
```

Прошить `usb-bench-vendor.uf2` через том RPI-RP2. Устройство **EADC USB Bulk
Bench**, VID:PID `1209:0002`, serial `EADC-BULK-001`. Контакты АЦП и Nucleo
не нужны. Для Linux браузеру может понадобиться правило udev, разрешающее
доступ к этому USB-устройству; это отдельный доступ от `/dev/ttyACM*`.
Скорость этой реализации нужно измерить на оборудовании, по компиляции её
определить нельзя.
