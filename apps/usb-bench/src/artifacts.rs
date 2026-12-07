use crate::{Options, Result};
use eadc_usb_bench_analysis::Trial;
use plotters::prelude::*;
use serde_json::json;
use std::{fmt::Write as _, fs, path::Path, process::Command};

fn command(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .current_dir(repo())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|| "unavailable".into())
}
fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
}
fn usb_info(port: &str) -> serde_json::Value {
    let name = Path::new(port)
        .canonicalize()
        .unwrap_or_else(|_| port.into());
    let Some(name) = name.file_name() else {
        return json!(null);
    };
    let path = Path::new("/sys/class/tty").join(name).join("device");
    let Ok(device) = path.canonicalize() else {
        return json!(null);
    };
    for p in device.ancestors() {
        if p.join("idVendor").exists() {
            let mut map = serde_json::Map::new();
            for key in [
                "idVendor",
                "idProduct",
                "manufacturer",
                "product",
                "serial",
                "speed",
                "busnum",
                "devnum",
            ] {
                if let Ok(value) = fs::read_to_string(p.join(key)) {
                    map.insert(key.into(), json!(value.trim()));
                }
            }
            map.insert("sysfs_path".into(), json!(p.display().to_string()));
            return map.into();
        }
    }
    json!(null)
}
pub fn metadata(opt: &Options) -> Result<()> {
    let meta = json!({
        "schema":"eadc-usb-cdc-bench-v1", "source":"RP2040 prefilled synthetic SRAM; no ADC/DSP/GUI",
        "started_unix_ms":crate::unix_ms(), "options":opt,
        "host_commit":command("git",&["rev-parse","HEAD"]),
        "host_dirty_status":command("git",&["status","--porcelain"]),
        "rustc":command("rustc",&["--version"]), "profile":"release",
        "os":command("uname",&["-a"]), "os_release":fs::read_to_string("/etc/os-release").ok(),
        "usb":usb_info(&opt.port), "baud_line_coding":115200, "read_buffer_bytes":65536,
        "read_timeout_ms":20, "usb_mode":"CDC ACM bulk, Full Speed, 64-byte endpoints",
        "validation":"header CRC32 + payload CRC32 + known pattern CRC + sequence + byte offset + stream nonce",
        "timing":"host monotonic clock; warmup excluded; first complete frame skipped at measurement boundary",
        "units":"decimal bytes/s; payload excludes 128-byte headers; wire means bytes read by OS API, not USB tokens",
        "limits":"throughput of this firmware/library/OS/receiver configuration; not absolute USB line limit"
    });
    fs::write(
        opt.out.join("metadata.json"),
        serde_json::to_vec_pretty(&meta)?,
    )?;
    for (from, to) in [
        ("Cargo.lock", "core-Cargo.lock"),
        ("firmware/usb-bench/Cargo.lock", "firmware-Cargo.lock"),
        ("apps/usb-bench/Cargo.lock", "receiver-Cargo.lock"),
        ("rust-toolchain.toml", "rust-toolchain.toml"),
    ] {
        fs::copy(repo().join(from), opt.out.join(to))?;
    }
    Ok(())
}
pub fn write(opt: &Options, trials: &[Trial]) -> Result<()> {
    let mut csv = String::from("trial,elapsed_s,interval_s,payload_bytes,wire_bytes,payload_bytes_per_s,wire_bytes_per_s,frames,missing_frames,partial_interval\n");
    let mut report = format!("# USB CDC: {}\n\nИсточник: синтетический SRAM RP2040, без ADC/DSP. Приёмник: native Rust, без GUI.\n\n\
Прогрев: {} с, измерение: {} с на прогон. МБ/с = 1 000 000 байт/с.\n\n\
| Прогон | Payload, МБ/с | CDC, МБ/с | Минимум полного интервала, МБ/с | Пропуски | CRC header/payload | Целостность | Завершён |\n\
|---|---:|---:|---:|---:|---|---|---|\n",opt.label,opt.warmup,opt.seconds);
    for t in trials {
        writeln!(
            report,
            "| {} | {:.6} | {:.6} | {} | {} | {}/{} | {} | {} |",
            t.trial,
            t.payload_bytes_per_s / 1e6,
            t.wire_bytes_per_s / 1e6,
            t.minimum_full_interval_payload_bytes_per_s
                .map(|v| format!("{:.6}", v / 1e6))
                .unwrap_or_else(|| "—".into()),
            t.counts.missing_frames,
            t.header_errors,
            t.payload_errors,
            t.integrity_ok,
            t.complete
        )?;
        for r in &t.intervals {
            writeln!(
                csv,
                "{},{:.6},{:.6},{},{},{:.3},{:.3},{},{},{}",
                r.trial,
                r.elapsed_s,
                r.interval_s,
                r.payload_bytes,
                r.wire_bytes,
                r.payload_bytes_per_s,
                r.wire_bytes_per_s,
                r.frames,
                r.missing_frames,
                r.partial_interval
            )?;
        }
    }
    let mut rates: Vec<_> = trials
        .iter()
        .filter(|t| t.valid())
        .map(|t| t.payload_bytes_per_s)
        .collect();
    rates.sort_by(f64::total_cmp);
    if !rates.is_empty() {
        let mean = rates.iter().sum::<f64>() / rates.len() as f64;
        let median = (rates[(rates.len() - 1) / 2] + rates[rates.len() / 2]) / 2.0;
        writeln!(report,"\nУспешных прогонов: {} из {} запрошенных. Payload: среднее {:.6}, медиана {:.6}, диапазон {:.6}…{:.6} МБ/с.",
            rates.len(),opt.repeat,mean/1e6,median/1e6,rates[0]/1e6,rates[rates.len()-1]/1e6)?;
    }
    if let Some(d) = trials.iter().find_map(|t| t.device.as_ref()) {
        writeln!(report,"\nПрошивка `{}` (dirty={}), SYS={} Гц, TX={} байт, запрос write до {} байт, payload={} байт, header={} байт.",
            d.firmware_commit,d.firmware_dirty,d.system_hz,d.tx_buffer,d.write_chunk,d.payload_bytes,d.header_bytes)?;
    }
    report.push_str(
        "\n![Скорость по времени](throughput.svg)\n\n\
Это измерение данной реализации CDC, библиотеки, USB-подключения, ОС и приёмника.\n\
Неполные прогоны и прогоны с нарушением целостности не входят в итоговые скорости.\n\
Payload — только проверенные полные уникальные блоки. Граничный блок исключён;\n\
неполный хвост не считается потерей. CDC — байты API ОС, без USB tokens/handshakes.\n\
Контрольные суммы payload вычисляются на хосте; RP2040 рассчитывает их один раз до старта.\n\
WouldBlock — нормальное противодавление, не потеря. Счётчик max_poll_gap включает прогрев;\n\
device_payload_progress — продвижение отправителя, а не подтверждение получения компьютером.\n\
Конфигурация и lockfiles сохранены рядом. Аналоговый источник и ADC не участвуют.\n",
    );
    fs::write(opt.out.join("intervals.csv"), csv)?;
    fs::write(opt.out.join("report.md"), report)?;
    fs::write(
        opt.out.join("summary.json"),
        serde_json::to_vec_pretty(&json!({"requested_trials":opt.repeat,
        "valid_trials":rates.len(),"all_trials_valid":trials.len()==opt.repeat && trials.iter().all(Trial::valid),
        "valid_payload_rates_bytes_per_s":rates}))?,
    )?;
    let path = opt.out.join("throughput.svg");
    let root = SVGBackend::new(&path, (1200, 600)).into_drawing_area();
    root.fill(&WHITE)?;
    let max_t = trials.iter().map(|t| t.elapsed_s).fold(1.0, f64::max);
    let max_rate = trials
        .iter()
        .flat_map(|t| &t.intervals)
        .map(|r| r.wire_bytes_per_s / 1e6)
        .fold(0.1, f64::max)
        * 1.1;
    let mut chart = ChartBuilder::on(&root)
        .caption(
            "USB CDC: prefilled RP2040 -> native Rust",
            ("sans-serif", 24),
        )
        .margin(20)
        .x_label_area_size(45)
        .y_label_area_size(75)
        .build_cartesian_2d(0.0..max_t, 0.0..max_rate)?;
    chart
        .configure_mesh()
        .x_desc("Measurement time, s (warmup excluded)")
        .y_desc("Throughput, MB/s (decimal)")
        .draw()?;
    for (i, t) in trials.iter().enumerate() {
        let color = Palette99::pick(i);
        chart
            .draw_series(LineSeries::new(
                t.intervals
                    .iter()
                    .map(|r| (r.elapsed_s, r.payload_bytes_per_s / 1e6)),
                color.stroke_width(2),
            ))?
            .label(format!(
                "Trial {} payload{}",
                t.trial,
                if t.valid() { "" } else { " INVALID" }
            ))
            .legend(move |(x, y)| {
                PathElement::new(
                    vec![(x, y), (x + 25, y)],
                    Palette99::pick(i).stroke_width(2),
                )
            });
        chart.draw_series(LineSeries::new(
            t.intervals
                .iter()
                .map(|r| (r.elapsed_s, r.wire_bytes_per_s / 1e6)),
            color.mix(0.35),
        ))?;
    }
    chart
        .configure_series_labels()
        .background_style(WHITE.mix(0.85))
        .border_style(BLACK)
        .draw()?;
    root.present()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eadc_usb_bench_analysis::{Counters, Interval};
    #[test]
    fn completed_measurement_writes_reusable_report_files() {
        let out = std::env::temp_dir().join(format!("eadc-usb-report-test-{}", crate::unix_ms()));
        fs::create_dir(&out).unwrap();
        let options = Options {
            port: "synthetic".into(),
            seconds: 1.0,
            warmup: 0.0,
            repeat: 1,
            out: out.clone(),
            label: "test".into(),
        };
        let trial = Trial {
            trial: 1,
            stream_id: 7,
            elapsed_s: 1.0,
            complete: true,
            integrity_ok: true,
            error: None,
            counts: Counters {
                frames: 10,
                wire_bytes: 42_240,
                ..Counters::default()
            },
            device: None,
            payload_bytes_per_s: 40_960.0,
            wire_bytes_per_s: 42_240.0,
            minimum_full_interval_payload_bytes_per_s: Some(40_960.0),
            header_errors: 0,
            payload_errors: 0,
            discarded_bytes: 0,
            trailing_partial_bytes: 0,
            read_calls: 10,
            read_timeouts: 0,
            maximum_read_gap_ms: 10.0,
            validation_wall_fraction: 0.1,
            device_would_block_delta: 0,
            device_write_calls_delta: 10,
            device_max_poll_gap_us: 10,
            device_payload_progress_bytes_per_s: Some(40_960.0),
            intervals: vec![Interval {
                trial: 1,
                elapsed_s: 1.0,
                interval_s: 1.0,
                payload_bytes: 40_960,
                wire_bytes: 42_240,
                payload_bytes_per_s: 40_960.0,
                wire_bytes_per_s: 42_240.0,
                frames: 10,
                missing_frames: 0,
                partial_interval: false,
            }],
        };
        write(&options, &[trial]).unwrap();
        assert!(fs::read_to_string(out.join("throughput.svg"))
            .unwrap()
            .contains("<svg"));
        assert!(fs::read_to_string(out.join("intervals.csv"))
            .unwrap()
            .contains("40960.000"));
        assert!(fs::read_to_string(out.join("report.md"))
            .unwrap()
            .contains("Успешных прогонов: 1"));
        assert!(fs::read_to_string(out.join("summary.json"))
            .unwrap()
            .contains("\"all_trials_valid\": true"));
        fs::remove_dir_all(out).unwrap();
    }
}
