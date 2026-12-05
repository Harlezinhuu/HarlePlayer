//! Visualizador: escuta o som que está saindo do PC (WASAPI "loopback", o mesmo
//! que gravadores de tela usam) e manda pro front, ~30x por segundo, quanto de
//! grave e de volume tem agora. Funciona com qualquer app: Spotify, navegador,
//! o próprio player… Nada é gravado: só dois números por quadro.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::AppHandle;

static ON: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Alguma tela quer o espectro inteiro (HUD Cosmos)? Só aí a FFT roda.
static SPECTRUM: AtomicBool = AtomicBool::new(false);
/// Quais janelas pediram (principal e wallpaper podem pedir ao mesmo tempo).
static WANTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn set_spectrum(window: &str, on: bool) {
    let mut w = WANTS.lock().unwrap_or_else(|e| e.into_inner());
    w.retain(|x| x != window);
    if on {
        w.push(window.to_string());
    }
    SPECTRUM.store(!w.is_empty(), Ordering::SeqCst);
}

pub fn spectrum_on() -> bool {
    SPECTRUM.load(Ordering::Relaxed)
}

/// Tamanho da FFT (≈43 ms a 48 kHz: bom pra grave sem atrasar o pulso).
pub const FFT_N: usize = 2048;
/// Quantas faixas de frequência vão pro front.
pub const BANDS: usize = 64;

pub fn set(app: &AppHandle, on: bool) {
    ON.store(on, Ordering::SeqCst);
    if on && !RUNNING.swap(true, Ordering::SeqCst) {
        let app = app.clone();
        std::thread::spawn(move || {
            while ON.load(Ordering::SeqCst) {
                // erro = trocou o fone/caixa de som, driver reiniciou… tenta de novo
                let _ = imp::run(&app);
                std::thread::sleep(Duration::from_millis(1500));
            }
            RUNNING.store(false, Ordering::SeqCst);
        });
    }
}

/// Mede graves (dois filtros passa-baixa em ~150 Hz) e volume geral, com ganho
/// automático: o pico vai caindo devagar, então música baixa também mexe.
pub struct Analyzer {
    alpha: f32,
    lp1: f32,
    lp2: f32,
    bass_acc: f32,
    lvl_acc: f32,
    n: u32,
    bass_peak: f32,
    lvl_peak: f32,
    // espectro
    rate: f32,
    ring: Vec<f32>,
    pos: usize,
    window: Vec<f32>,
    cos: Vec<f32>,
    sin: Vec<f32>,
    band_peak: f32,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Analyzer {
    pub fn new(rate: u32) -> Self {
        let dt = 1.0 / rate.max(8000) as f32;
        let rc = 1.0 / (2.0 * std::f32::consts::PI * 150.0);
        Analyzer {
            alpha: dt / (rc + dt),
            lp1: 0.0,
            lp2: 0.0,
            bass_acc: 0.0,
            lvl_acc: 0.0,
            n: 0,
            bass_peak: 0.02,
            lvl_peak: 0.02,
            rate: rate.max(8000) as f32,
            ring: vec![0.0; FFT_N],
            pos: 0,
            window: (0..FFT_N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FFT_N as f32).cos()).collect(),
            cos: (0..FFT_N / 2).map(|i| (-2.0 * std::f32::consts::PI * i as f32 / FFT_N as f32).cos()).collect(),
            sin: (0..FFT_N / 2).map(|i| (-2.0 * std::f32::consts::PI * i as f32 / FFT_N as f32).sin()).collect(),
            band_peak: 1e-3,
            re: vec![0.0; FFT_N],
            im: vec![0.0; FFT_N],
        }
    }

    pub fn push(&mut self, s: f32) {
        self.lp1 += self.alpha * (s - self.lp1);
        self.lp2 += self.alpha * (self.lp1 - self.lp2);
        self.bass_acc += self.lp2 * self.lp2;
        self.lvl_acc += s * s;
        self.n += 1;
        self.ring[self.pos] = s;
        self.pos = (self.pos + 1) % FFT_N;
    }

    /// Espectro das últimas FFT_N amostras: BANDS faixas (40 Hz–16 kHz, escala
    /// de oitavas), cada uma 0–255, com ganho automático.
    pub fn spectrum(&mut self) -> Vec<u8> {
        let n = FFT_N;
        // reaproveita os mesmos vetores (antes alocava dois novos 30x por segundo)
        let (mut re, mut im) = (std::mem::take(&mut self.re), std::mem::take(&mut self.im));
        for i in 0..n {
            re[i] = self.ring[(self.pos + i) % n] * self.window[i];
            im[i] = 0.0;
        }
        fft(&mut re, &mut im, &self.cos, &self.sin);
        let bin_hz = self.rate / n as f32;
        let (lo, hi) = (40f32, 16000f32.min(self.rate / 2.0 - bin_hz));
        let mut out = Vec::with_capacity(BANDS);
        let mut vals = [0f32; BANDS];
        for (b, v) in vals.iter_mut().enumerate() {
            let f0 = lo * (hi / lo).powf(b as f32 / BANDS as f32);
            let f1 = lo * (hi / lo).powf((b + 1) as f32 / BANDS as f32);
            let (i0, i1) = ((f0 / bin_hz).floor() as usize, ((f1 / bin_hz).ceil() as usize).max((f0 / bin_hz).floor() as usize + 1));
            let mut m = 0f32;
            for i in i0.max(1)..i1.min(n / 2) {
                m = m.max((re[i] * re[i] + im[i] * im[i]).sqrt());
            }
            // agudo tem bem menos energia: +3 dB por oitava acima de ~200 Hz
            let tilt = ((f0 + f1) / 2.0 / 200.0).max(1.0).sqrt();
            *v = m * tilt;
        }
        let top = vals.iter().cloned().fold(0f32, f32::max);
        self.band_peak = (self.band_peak * 0.995).max(top).max(1e-3);
        for v in vals {
            // escala de dB com 42 dB de faixa útil
            let db = 20.0 * (v / self.band_peak).max(1e-6).log10();
            out.push(((db + 42.0) / 42.0 * 255.0).clamp(0.0, 255.0) as u8);
        }
        self.re = re;
        self.im = im;
        out
    }

    /// (graves, volume), cada um de 0 a 1.
    pub fn take(&mut self) -> (f32, f32) {
        let (b, l) = if self.n == 0 {
            (0.0, 0.0)
        } else {
            ((self.bass_acc / self.n as f32).sqrt(), (self.lvl_acc / self.n as f32).sqrt())
        };
        self.bass_acc = 0.0;
        self.lvl_acc = 0.0;
        self.n = 0;
        self.bass_peak = (self.bass_peak * 0.997).max(b).max(0.02);
        self.lvl_peak = (self.lvl_peak * 0.997).max(l).max(0.02);
        ((b / self.bass_peak).min(1.0), (l / self.lvl_peak).min(1.0))
    }
}

/// FFT radix-2 no lugar (n potência de 2; cos/sin com n/2 valores).
pub fn fft(re: &mut [f32], im: &mut [f32], cos: &[f32], sin: &[f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = n / len;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wr, wi) = (cos[k * step], sin[k * step]);
                let (a, b) = (start + k, start + k + len / 2);
                let (xr, xi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                re[b] = re[a] - xr;
                im[b] = im[a] - xi;
                re[a] += xr;
                im[a] += xi;
            }
        }
        len <<= 1;
    }
}

#[cfg(windows)]
mod imp {
    use super::{spectrum_on, Analyzer, ON};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Emitter};
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};

    pub fn run(app: &AppHandle) -> Result<(), String> {
        unsafe { run_inner(app).map_err(|e| e.to_string()) }
    }

    unsafe fn run_inner(app: &AppHandle) -> windows::core::Result<()> {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let fmt = client.GetMixFormat()?;
        let channels = ((*fmt).nChannels as usize).max(1);
        let bits = (*fmt).wBitsPerSample;
        let rate = (*fmt).nSamplesPerSec;
        let block = ((*fmt).nBlockAlign as usize).max(1);
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, fmt, None);
        CoTaskMemFree(Some(fmt as *const _));
        init?;
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        let mut an = Analyzer::new(rate);
        let mut last = Instant::now();
        let mut was_silent = false;
        let result = (|| -> windows::core::Result<()> {
            while ON.load(Ordering::SeqCst) {
                // o buffer do Windows guarda 200 ms: acordar a cada 20 ms já sobra
                std::thread::sleep(Duration::from_millis(20));
                let mut packet = cap.GetNextPacketSize()?;
                while packet > 0 {
                    let mut data: *mut u8 = std::ptr::null_mut();
                    let mut frames = 0u32;
                    let mut flags = 0u32;
                    cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    let silent = flags & 2 != 0; // AUDCLNT_BUFFERFLAGS_SILENT
                    for f in 0..frames as usize {
                        if silent || data.is_null() {
                            an.push(0.0);
                            continue;
                        }
                        let p = data.add(f * block);
                        let mut sum = 0f32;
                        for c in 0..channels {
                            sum += match bits {
                                32 => (p.add(c * 4) as *const f32).read_unaligned(),
                                16 => (p.add(c * 2) as *const i16).read_unaligned() as f32 / 32768.0,
                                _ => 0.0,
                            };
                        }
                        an.push(sum / channels as f32);
                    }
                    cap.ReleaseBuffer(frames)?;
                    packet = cap.GetNextPacketSize()?;
                }
                if last.elapsed() >= Duration::from_millis(33) {
                    last = Instant::now();
                    let (b, l) = an.take();
                    // silêncio: avisa uma vez e para de mandar até voltar som
                    let silent = b < 0.003 && l < 0.003;
                    if silent && was_silent {
                        continue;
                    }
                    was_silent = silent;
                    // só pras janelas que desenham o grave (não pro aviso/letra flutuante)
                    for w in ["main", "wallpaper", "mini", "cosmos"] {
                        let _ = app.emit_to(w, "audio-level", [b, l]);
                    }
                    if spectrum_on() {
                        let sp = an.spectrum();
                        for w in ["main", "wallpaper", "cosmos"] {
                            let _ = app.emit_to(w, "audio-spectrum", &sp);
                        }
                    }
                }
            }
            Ok(())
        })();
        let _ = client.Stop();
        for w in ["main", "wallpaper", "mini", "cosmos"] {
            let _ = app.emit_to(w, "audio-level", [0.0f32, 0.0f32]);
        }
        result
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn run(_app: &tauri::AppHandle) -> Result<(), String> {
        Err("Visualizador só no Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::{fft, Analyzer, BANDS, FFT_N};

    fn feed(freq: f32, secs: f32) -> (f32, f32) {
        let rate = 48_000u32;
        let mut a = Analyzer::new(rate);
        // primeiro um trecho de referência com grave forte, pra calibrar o pico
        for i in 0..(rate / 2) {
            a.push((i as f32 * 60.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5);
        }
        a.take();
        // descarta 20 ms (o filtro ainda está "saindo" do grave anterior)
        let skip = rate / 50;
        for i in 0..skip {
            a.push((i as f32 * freq * std::f32::consts::TAU / rate as f32).sin() * 0.5);
        }
        a.take();
        for i in skip..skip + (rate as f32 * secs) as u32 {
            a.push((i as f32 * freq * std::f32::consts::TAU / rate as f32).sin() * 0.5);
        }
        a.take()
    }

    #[test]
    fn espectro_acha_a_frequencia() {
        for (freq, rate) in [(100.0f32, 48000u32), (1000.0, 48000), (8000.0, 44100)] {
            let mut a = Analyzer::new(rate);
            for i in 0..FFT_N * 2 {
                a.push((2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin() * 0.5);
            }
            let sp = a.spectrum();
            assert_eq!(sp.len(), BANDS);
            let peak = sp.iter().enumerate().max_by_key(|(_, v)| **v).unwrap().0;
            // faixa esperada pela escala de oitavas 40 Hz–16 kHz
            let want = ((freq / 40.0).ln() / (16000f32 / 40.0).ln() * BANDS as f32) as usize;
            assert!((peak as i32 - want as i32).abs() <= 2, "{freq} Hz caiu na faixa {peak}, esperado ~{want}");
            assert!(sp[peak] > 200);
            // longe do tom fica baixo
            let far = if want > 32 { 2 } else { BANDS - 3 };
            assert!(sp[far] < 100, "{freq} Hz: faixa {far} = {}", sp[far]);
        }
    }

    #[test]
    fn fft_de_impulso_e_plana() {
        let n = 16;
        let cos: Vec<f32> = (0..n / 2).map(|i| (-2.0 * std::f32::consts::PI * i as f32 / n as f32).cos()).collect();
        let sin: Vec<f32> = (0..n / 2).map(|i| (-2.0 * std::f32::consts::PI * i as f32 / n as f32).sin()).collect();
        let mut re = vec![0f32; n];
        let mut im = vec![0f32; n];
        re[0] = 1.0;
        fft(&mut re, &mut im, &cos, &sin);
        assert!(re.iter().all(|v| (v - 1.0).abs() < 1e-5) && im.iter().all(|v| v.abs() < 1e-5));
    }

    #[test]
    fn grave_mexe_e_agudo_nao() {
        let (bass_low, lvl_low) = feed(60.0, 0.05);
        let (bass_high, lvl_high) = feed(5000.0, 0.05);
        assert!(bass_low > 0.8, "60 Hz deveria dar grave alto: {bass_low}");
        assert!(bass_high < 0.1, "5 kHz não deveria dar grave: {bass_high}");
        assert!(lvl_low > 0.8 && lvl_high > 0.8, "volume parecido: {lvl_low} {lvl_high}");
    }

    #[test]
    fn silencio_da_zero() {
        let mut a = Analyzer::new(44_100);
        for _ in 0..1000 {
            a.push(0.0);
        }
        assert_eq!(a.take(), (0.0, 0.0));
        assert_eq!(a.take(), (0.0, 0.0)); // sem amostras
    }
}
