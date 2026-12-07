mod artifacts;

use eadc_usb_bench_analysis::{interval, Counters, Tracker, Trial};
use eadc_usb_bench_protocol::{Decoder, BOOT, START};
use serde::Serialize;
use std::{
    error::Error,
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Debug, Serialize)]
pub struct Options {
    port: String,
    seconds: f64,
    warmup: f64,
    repeat: usize,
    out: PathBuf,
    label: String,
}
fn options() -> Result<Option<Options>> {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else {
        help();
        return Ok(None);
    };
    if command == "list" {
        for port in serialport::available_ports()? {
            println!("{} {:?}", port.port_name, port.port_type);
        }
        return Ok(None);
    }
    if command == "boot" {
        if args.next().as_deref() != Some("--port") {
            return Err("boot --port PORT".into());
        }
        let name = args.next().ok_or("не указан порт")?;
        let mut port = serialport::new(name, 115200)
            .timeout(Duration::from_secs(1))
            .open()?;
        port.write_data_terminal_ready(true)?;
        port.write_all(BOOT)?;
        let _ = port.flush();
        std::thread::sleep(Duration::from_millis(100));
        println!("Команда BOOT отправлена; ожидай накопитель RPI-RP2.");
        return Ok(None);
    }
    if command == "--help" || command == "-h" {
        help();
        return Ok(None);
    }
    if command != "run" {
        return Err("ожидается list или run".into());
    }
    let mut opt = Options {
        port: String::new(),
        seconds: 30.0,
        warmup: 2.0,
        repeat: 3,
        out: PathBuf::from(format!("artifacts/usb-cdc/{}", unix_ms())),
        label: String::new(),
    };
    while let Some(key) = args.next() {
        let value = args.next().ok_or("у параметра нет значения")?;
        match key.as_str() {
            "--port" => opt.port = value,
            "--seconds" => opt.seconds = value.parse()?,
            "--warmup" => opt.warmup = value.parse()?,
            "--repeat" => opt.repeat = value.parse()?,
            "--out" => opt.out = value.into(),
            "--label" => opt.label = value,
            _ => return Err(format!("неизвестный параметр {key}").into()),
        }
    }
    if opt.port.is_empty()
        || !opt.seconds.is_finite()
        || !(1.0..=3600.0).contains(&opt.seconds)
        || !opt.warmup.is_finite()
        || !(0.0..=60.0).contains(&opt.warmup)
        || !(1..=100).contains(&opt.repeat)
    {
        return Err("проверь --port, seconds 1..3600, warmup 0..60, repeat 1..100".into());
    }
    Ok(Some(opt))
}
fn help() {
    println!(
        "USB CDC: синтетический RP2040 → native Rust, без ADC/GUI.\n\
eadc-usb-bench list\n\
eadc-usb-bench boot --port /dev/ttyACM0\n\
eadc-usb-bench run --port /dev/ttyACM0 [--seconds 30] [--warmup 2] [--repeat 3]\n\
  [--out artifacts/usb-cdc/run-name] [--label 'плата, кабель, USB-порт/хаб']\n\
Сохраняются metadata.json, trial-*.json, intervals.csv, throughput.svg, report.md.\n\
Ctrl+C сохраняет незавершённый прогон как incomplete."
    );
}
pub fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

fn measure(opt: &Options, index: usize, stop: &AtomicBool) -> Result<Trial> {
    let mut port = serialport::new(&opt.port, 115200)
        .dtr_on_open(false)
        .timeout(Duration::from_millis(20))
        .open()?;
    port.clear(serialport::ClearBuffer::All)?;
    port.write_data_terminal_ready(true)?;
    let id = (unix_ms() as u32).wrapping_add(index as u32);
    port.write_all(START)?;
    port.write_all(&id.to_le_bytes())?;
    let mut decoder = Decoder::new();
    let mut tracker = Tracker::new(id);
    let mut data = [0; 65_536];
    let opened = Instant::now();
    let mut first_data = None;
    let mut measurement = None;
    let mut error = None;
    let mut base_errors = (0, 0, 0);
    let mut read_calls = 0;
    let mut read_timeouts = 0;
    let mut validation = Duration::ZERO;
    let mut last_read = None;
    let mut max_gap = Duration::ZERO;
    let mut rows = Vec::new();
    let mut previous = Counters::default();
    let mut previous_s = 0.0;
    loop {
        if stop.load(Ordering::Relaxed) {
            error = Some("прервано Ctrl+C".into());
            break;
        }
        if measurement.is_some_and(|start: Instant| start.elapsed().as_secs_f64() >= opt.seconds) {
            break;
        }
        if measurement.is_none()
            && first_data.is_some_and(|start: Instant| start.elapsed().as_secs_f64() >= opt.warmup)
        {
            measurement = Some(Instant::now());
            tracker = Tracker::new(id);
            base_errors = (
                decoder.header_errors,
                decoder.payload_errors,
                decoder.discarded_bytes,
            );
        }
        let n = match port.read(&mut data) {
            Ok(0) => {
                error = Some("порт вернул EOF".into());
                break;
            }
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) =>
            {
                if measurement.is_some() {
                    read_timeouts += 1;
                }
                if first_data.is_none() && opened.elapsed() > Duration::from_secs(5) {
                    error = Some(
                        "за 5 с нет корректных кадров нужного сеанса; проверь bench-прошивку"
                            .into(),
                    );
                    break;
                }
                continue;
            }
            Err(e) => {
                error = Some(e.to_string());
                break;
            }
        };
        let arrival = Instant::now();
        if measurement.is_some() {
            read_calls += 1;
            tracker.counts.wire_bytes += n as u64;
            if let Some(last) = last_read {
                max_gap = max_gap.max(arrival - last);
            }
            last_read = Some(arrival);
        }
        let processing = Instant::now();
        decoder.feed(&data[..n], |h| {
            if h.stream_id == id && first_data.is_none() {
                first_data = Some(Instant::now());
            }
            tracker.accept(h);
        });
        if let Some(start) = measurement {
            validation += processing.elapsed();
            let elapsed = start.elapsed().as_secs_f64();
            if elapsed - previous_s >= 1.0 {
                let row = interval(
                    index,
                    elapsed,
                    previous_s,
                    &tracker.counts,
                    &previous,
                    false,
                );
                println!("Прогон {index}: {elapsed:.1} с; payload {:.3} МБ/с; CDC {:.3} МБ/с; пропусков {}",
                    row.payload_bytes_per_s / 1e6,row.wire_bytes_per_s / 1e6,tracker.counts.missing_frames);
                previous = tracker.counts.clone();
                previous_s = elapsed;
                rows.push(row);
            }
        } else if first_data.is_none() && opened.elapsed() > Duration::from_secs(5) {
            error = Some("нет валидных кадров бенчмарка".into());
            break;
        }
    }
    let elapsed = measurement
        .map(|s| s.elapsed().as_secs_f64())
        .unwrap_or(0.0);
    let _ = port.write_data_terminal_ready(false);
    let (header_errors, payload_errors, discarded_bytes) = (
        decoder.header_errors - base_errors.0,
        decoder.payload_errors - base_errors.1,
        decoder.discarded_bytes - base_errors.2,
    );
    if elapsed > previous_s {
        rows.push(interval(
            index,
            elapsed,
            previous_s,
            &tracker.counts,
            &previous,
            true,
        ));
    }
    let minimum = rows
        .iter()
        .filter(|r| !r.partial_interval)
        .map(|r| r.payload_bytes_per_s)
        .reduce(f64::min);
    let mut blocked = 0;
    let mut writes = 0;
    let mut gap = 0;
    let mut device_rate = None;
    if let (Some(first), Some(last)) = (&tracker.first, &tracker.last) {
        blocked = last.would_block.wrapping_sub(first.would_block);
        writes = last.write_calls.wrapping_sub(first.write_calls);
        gap = last.max_poll_gap_us;
        if last.device_us > first.device_us && last.payload_before >= first.payload_before {
            device_rate = Some(
                (last.payload_before - first.payload_before) as f64 * 1e6
                    / (last.device_us - first.device_us) as f64,
            );
        }
    }
    let c = &tracker.counts;
    let integrity = c.frames > 0
        && c.missing_frames == 0
        && c.duplicates == 0
        && c.discontinuities == 0
        && c.offset_errors == 0
        && c.stale_frames == 0
        && c.config_changes == 0
        && header_errors == 0
        && payload_errors == 0
        && discarded_bytes == 0;
    let trial = Trial {
        trial: index,
        stream_id: id,
        elapsed_s: elapsed,
        complete: elapsed >= opt.seconds && error.is_none(),
        integrity_ok: integrity,
        error,
        payload_bytes_per_s: c.payload_bytes() as f64 / elapsed.max(1e-9),
        wire_bytes_per_s: c.wire_bytes as f64 / elapsed.max(1e-9),
        minimum_full_interval_payload_bytes_per_s: minimum,
        counts: tracker.counts,
        device: tracker.device,
        header_errors,
        payload_errors,
        discarded_bytes,
        trailing_partial_bytes: decoder.pending_bytes(),
        read_calls,
        read_timeouts,
        maximum_read_gap_ms: max_gap.as_secs_f64() * 1000.0,
        validation_wall_fraction: validation.as_secs_f64() / elapsed.max(1e-9),
        device_would_block_delta: blocked,
        device_write_calls_delta: writes,
        device_max_poll_gap_us: gap,
        device_payload_progress_bytes_per_s: device_rate,
        intervals: rows,
    };
    Ok(trial)
}

fn run() -> Result<()> {
    let Some(opt) = options()? else {
        return Ok(());
    };
    if cfg!(debug_assertions) {
        return Err("измерения запускать только в --release".into());
    }
    if let Some(parent) = opt.out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(&opt.out)?; // Не перезаписывать результаты предыдущего прогона.
    artifacts::metadata(&opt)?;
    let stop = Arc::new(AtomicBool::new(false));
    let handler = stop.clone();
    ctrlc::set_handler(move || handler.store(true, Ordering::Relaxed))?;
    let mut trials = Vec::new();
    for i in 1..=opt.repeat {
        println!(
            "Прогон {i}/{}: прогрев {} с, замер {} с",
            opt.repeat, opt.warmup, opt.seconds
        );
        match measure(&opt, i, &stop) {
            Ok(t) => {
                fs::write(
                    opt.out.join(format!("trial-{i:02}.json")),
                    serde_json::to_vec_pretty(&t)?,
                )?;
                let failed = !t.valid();
                trials.push(t);
                artifacts::write(&opt, &trials)?;
                if failed {
                    break;
                }
            }
            Err(e) => {
                fs::write(opt.out.join("error.txt"), e.to_string())?;
                return Err(e);
            }
        }
    }
    println!("Артефакты: {}", opt.out.display());
    if trials.len() != opt.repeat || trials.iter().any(|t| !t.valid()) {
        return Err("прогон не завершён или нарушена целостность; результаты сохранены".into());
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("Ошибка: {e}");
        std::process::exit(1);
    }
}
