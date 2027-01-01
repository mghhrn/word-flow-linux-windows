//! Developer tool. Never shipped.
#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use wordflow_core::audio::{Resampler, mix_down};
use wordflow_core::catalogue::Catalogue;
use wordflow_core::languages::{LanguageStore, PackState};
use wordflow_core::speech::{Draft, SpeechEngine, SpeechModel};
use wordflow_engine::{TinyAsrEngine, default_threads};
use wordflow_packs::{HttpDownloader, PackFolder};

const USAGE: &str = "\
dev transcribe file.wav [language] [model.tzf] [words...]
dev score [folder] [language]   errors in every clip that has a .txt beside it
dev same [folder] [language]    compares the text with the Mac app's, in mac.tsv; fails if a word differs
dev ahead [folder]              time left at the end when working ahead, as if each clip were being spoken
dev bench [file.wav]            time per recognition with 1, 2, 4 and 6 threads
dev install pack folder         downloads a pack for real and loads it";

type Outcome<T> = Result<T, Box<dyn Error>>;

fn main() -> Outcome<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let folder = || PathBuf::from(arguments.get(1).map_or("testdata", String::as_str));
    let language = || arguments.get(2).map_or("en", String::as_str);
    match arguments.first().map(String::as_str) {
        Some("transcribe") if arguments.len() > 1 => {
            let language = language();
            let model = match arguments.get(3) {
                Some(file) => SpeechModel { id: "custom".into(), file: file.into(), codes: vec![language.into()] },
                None => bundled(language)?,
            };
            let words = arguments.get(4..).unwrap_or_default();
            let mut engine = engine(default_threads());
            engine.load(&model)?;
            println!(
                "{}",
                engine.transcribe(&read_wav(Path::new(&arguments[1]))?, language, words, &Draft::default())?
            );
            Ok(())
        }
        Some("score") => score(&folder(), language()),
        Some("same") => same(&folder(), language()),
        Some("ahead") => ahead(&folder()),
        Some("bench") => bench(Path::new(arguments.get(1).map_or("testdata/jfk.wav", String::as_str))),
        Some("install") if arguments.len() > 2 => install(&arguments[1], Path::new(&arguments[2])),
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}

fn models() -> PathBuf {
    std::env::var_os("WORDFLOW_MODELS").map_or("models".into(), PathBuf::from)
}

fn engine(threads: usize) -> TinyAsrEngine {
    TinyAsrEngine::new(models().join("silero_vad.onnx"), threads)
}

/// The model of a language that is installed with the app.
fn bundled(language: &str) -> Outcome<SpeechModel> {
    let pack = Catalogue::shared().pack_containing(language).filter(|pack| pack.is_bundled());
    let pack = pack.ok_or("not a bundled language: name a model file too")?;
    let codes = pack.languages.iter().map(|language| language.code.clone()).collect();
    Ok(SpeechModel { id: pack.id.clone(), file: models().join(pack.file_name()), codes })
}

/// 16-bit or 32-bit float WAV of any rate, as 16 kHz mono.
fn read_wav(file: &Path) -> Outcome<Vec<f32>> {
    let bytes = fs::read(file)?;
    if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("not a WAV file".into());
    }
    let (mut format, mut rest) = (None, &bytes[12..]);
    while rest.len() >= 8 {
        let size = u32::from_le_bytes(rest[4..8].try_into()?) as usize;
        let body = rest[8..].get(..size).unwrap_or(&rest[8..]);
        match &rest[..4] {
            b"fmt " => {
                let number = |at: usize| u16::from_le_bytes([body[at], body[at + 1]]);
                format = Some((number(2) as usize, u32::from_le_bytes(body[4..8].try_into()?), number(14)));
            }
            b"data" => {
                let (channels, rate, bits) = format.ok_or("no format")?;
                let interleaved: Vec<f32> = match bits {
                    16 => body.chunks_exact(2).map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0).collect(),
                    32 => body.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect(),
                    _ => return Err("only 16-bit and 32-bit float WAV files".into()),
                };
                let (mut mono, mut samples) = (Vec::new(), Vec::new());
                mix_down(&interleaved, channels, &mut mono);
                let mut resampler = Resampler::new(rate);
                resampler.push(&mono, &mut samples);
                resampler.finish(&mut samples);
                return Ok(samples);
            }
            _ => {}
        }
        rest = rest.get(8 + size + size % 2..).unwrap_or_default();
    }
    Err("no sound in the file".into())
}

/// Name, samples, and what is really said, if known.
type Clip = (String, Vec<f32>, Option<String>);

fn clips(folder: &Path) -> Outcome<Vec<Clip>> {
    let mut files: Vec<PathBuf> =
        fs::read_dir(folder)?.map(|entry| entry.map(|e| e.path())).collect::<Result<_, _>>()?;
    files.retain(|file| file.extension().is_some_and(|e| e == "wav"));
    files.sort();
    files
        .iter()
        .map(|file| {
            let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            Ok((name, read_wav(file)?, fs::read_to_string(file.with_extension("txt")).ok()))
        })
        .collect()
}

fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase().replace('’', "'");
    text.split(|c: char| !(c.is_alphanumeric() || c == '\'')).filter(|w| !w.is_empty()).map(String::from).collect()
}

/// Reference words missing from the result, and all errors, by edit distance.
fn errors(reference: &[String], result: &[String]) -> (usize, usize) {
    let mut row: Vec<(usize, usize)> = (0..=result.len()).map(|i| (i, 0)).collect(); // (errors, lost)
    for (i, word) in reference.iter().enumerate() {
        let mut next = vec![(i + 1, i + 1)];
        for (j, other) in result.iter().enumerate() {
            let matched = (row[j].0 + usize::from(word != other), row[j].1);
            let lost = (row[j + 1].0 + 1, row[j + 1].1 + 1);
            let extra = (next[j].0 + 1, next[j].1);
            next.push(matched.min(lost).min(extra));
        }
        row = next;
    }
    let (total, lost) = row[result.len()];
    (lost, total)
}

fn score(folder: &Path, language: &str) -> Outcome<()> {
    let mut engine = engine(default_threads());
    engine.load(&bundled(language)?)?;
    let (mut lost, mut total, mut of) = (0, 0, 0);
    for (name, samples, reference) in clips(folder)? {
        let text = engine.transcribe(&samples, language, &[], &Draft::default())?;
        println!("{name}  {text}");
        if let Some(reference) = reference {
            let reference = words(&reference);
            let e = errors(&reference, &words(&text));
            (lost, total, of) = (lost + e.0, total + e.1, of + reference.len());
        }
    }
    println!("\n{of} words, {lost} lost, {total} errors");
    Ok(())
}

/// The engine must hear the same words on every system. Punctuation may differ here and there: when two readings are
/// almost equally likely, the rounding of a system's mathematical functions decides.
fn same(folder: &Path, language: &str) -> Outcome<()> {
    let expected = fs::read_to_string(folder.join("mac.tsv"))?;
    let mut engine = engine(default_threads());
    engine.load(&bundled(language)?)?;
    let (mut identical, mut punctuation, mut different) = (0, 0, 0);
    for line in expected.lines().filter(|line| !line.starts_with('#')) {
        let (name, mac) = line.split_once('\t').ok_or("mac.tsv: a line without a tab")?;
        let samples = read_wav(&folder.join(name).with_extension("wav"))?;
        let text = engine.transcribe(&samples, language, &[], &Draft::default())?;
        if text == mac {
            identical += 1;
            continue;
        }
        let count = if words(&text) == words(mac) { &mut punctuation } else { &mut different };
        *count += 1;
        println!("{name}\n  Mac:  {mac}\n  here: {text}");
    }
    println!("{identical} identical, {punctuation} with other punctuation, {different} with other words");
    if different > 0 || identical + punctuation == 0 { Err("not the same text".into()) } else { Ok(()) }
}

fn ahead(folder: &Path) -> Outcome<()> {
    let mut engine = engine(default_threads());
    engine.load(&bundled("en")?)?;
    let mut recordings: Vec<_> = clips(folder)?.into_iter().map(|(name, samples, _)| (name, samples)).collect();
    recordings.push(("all in one".into(), recordings.iter().flat_map(|(_, samples)| samples.clone()).collect()));
    for (name, samples) in recordings {
        let draft = Draft::default();
        let mut longest = Duration::ZERO;
        for end in (6400..samples.len()).step_by(6400) {
            loop {
                let start = Instant::now();
                let more = engine.work_ahead(&samples[..end], "en", &[], &draft)?;
                longest = longest.max(start.elapsed());
                if !more {
                    break;
                }
            }
        }
        let start = Instant::now();
        let early = engine.transcribe(&samples, "en", &[], &draft)?;
        let left = start.elapsed();
        let start = Instant::now();
        let plain = engine.transcribe(&samples, "en", &[], &Draft::default())?;
        println!(
            "{name}  {:.1} s: at the end {} ms instead of {} ms, longest step {} ms, {}",
            samples.len() as f64 / 16_000.0,
            left.as_millis(),
            start.elapsed().as_millis(),
            longest.as_millis(),
            if early == plain { "same text".into() } else { format!("DIFFERENT\n  plain {plain}\n  early {early}") }
        );
    }
    Ok(())
}

fn bench(file: &Path) -> Outcome<()> {
    let samples = read_wav(file)?;
    println!("{:.1} s of audio", samples.len() as f64 / 16_000.0);
    for threads in [1, 2, 4, 6] {
        let mut engine = engine(threads);
        let start = Instant::now();
        engine.load(&bundled("en")?)?;
        let load = start.elapsed();
        let mut times = Vec::new();
        for _ in 0..11 {
            // A pause between runs, as between real dictations: the cores slow down when idle.
            std::thread::sleep(Duration::from_millis(150));
            let start = Instant::now();
            engine.transcribe(&samples, "en", &[], &Draft::default())?;
            times.push(start.elapsed().as_millis());
        }
        times.sort();
        println!("{threads} threads: median {} ms, worst {} ms, load {} ms", times[5], times[10], load.as_millis());
    }
    Ok(())
}

fn install(id: &str, folder: &Path) -> Outcome<()> {
    let pack = Catalogue::shared().packs.iter().find(|pack| pack.id == id).ok_or("no such pack")?;
    let storage = PackFolder::new(folder.into());
    let downloader = HttpDownloader::new(storage.work_folder());
    let store = LanguageStore::new(
        Catalogue::shared().clone(),
        models(),
        BTreeSet::new(),
        Box::new(storage),
        Box::new(downloader),
        Box::new(|| {
            print!(".");
            let _ = std::io::stdout().flush();
        }),
    );
    let start = Instant::now();
    store.download(pack);
    store.finish_download(pack);
    println!();
    if store.pack_state(pack) != PackState::Installed {
        return Err(format!("{:?}", store.pack_state(pack)).into());
    }
    println!("installed in {:.1} s", start.elapsed().as_secs_f64());
    // Loading also checks the pack's language codes against the catalogue.
    engine(default_threads()).load(&store.model(pack))?;
    println!("codes confirmed: {:?}", store.model(pack).codes);
    Ok(())
}
