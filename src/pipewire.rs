//! Automatic PipeWire virtual null-sink (`senselpad_fx`) routing for live audio FX/EQ.
//! Uses `pactl` to load a temporary virtual sink, route matching streams (e.g. Spotify)
//! into `senselpad_in`, and unconditionally restore original routing on teardown.

use std::collections::HashMap;
use std::process::Command;

pub const VIRTUAL_SINK_NAME: &str = "senselpad_fx";
pub const CAPTURE_NODE_NAME: &str = "senselpad_in";
pub const PLAYBACK_NODE_NAME: &str = "senselpad_out";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppFilter {
    App(String),
    All,
}

impl AppFilter {
    pub fn describe(&self) -> String {
        match self {
            Self::App(name) => name.clone(),
            Self::All => "all apps".to_owned(),
        }
    }

    pub fn matches(&self, si: &SinkInput) -> bool {
        let app_lo = si.app_name.to_ascii_lowercase();
        let node_lo = si.node_name.to_ascii_lowercase();
        let media_lo = si.media_name.to_ascii_lowercase();

        // Never route our own output or screenreader speech synthesizer into the loop
        if node_lo == PLAYBACK_NODE_NAME
            || node_lo == CAPTURE_NODE_NAME
            || app_lo.contains("senselpad")
            || app_lo.contains("speech-dispatcher")
            || node_lo.contains("speech-dispatcher")
        {
            return false;
        }

        match self {
            Self::All => true,
            Self::App(pat) => {
                let pat = pat.to_ascii_lowercase();
                app_lo.contains(&pat) || node_lo.contains(&pat) || media_lo.contains(&pat)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkInput {
    pub id: u32,
    pub sink_id: u32,
    pub app_name: String,
    pub node_name: String,
    pub media_name: String,
}

impl SinkInput {
    pub fn display_label(&self) -> String {
        let base = if !self.app_name.is_empty() {
            self.app_name.as_str()
        } else if !self.node_name.is_empty() {
            self.node_name.as_str()
        } else {
            self.media_name.as_str()
        };
        format!("{base} (#{})", self.id)
    }
}

/// Parse `pactl list sink-inputs` stdout into structured `SinkInput` records.
pub fn parse_sink_inputs(text: &str) -> Vec<SinkInput> {
    let mut out = Vec::new();
    let mut cur: Option<SinkInput> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("Sink Input #") {
            if let Some(prev) = cur.take() {
                out.push(prev);
            }
            if let Ok(id) = rest.trim().parse::<u32>() {
                cur = Some(SinkInput {
                    id,
                    sink_id: 0,
                    app_name: String::new(),
                    node_name: String::new(),
                    media_name: String::new(),
                });
            }
            continue;
        }

        let Some(ref mut si) = cur else {
            continue;
        };

        if let Some(rest) = line.strip_prefix("Sink:") {
            if let Ok(sid) = rest.trim().parse::<u32>() {
                si.sink_id = sid;
            }
        } else if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"');
            match key {
                "application.name" => si.app_name = val.to_owned(),
                "node.name" => si.node_name = val.to_owned(),
                "media.name" => si.media_name = val.to_owned(),
                _ => {}
            }
        }
    }
    if let Some(prev) = cur {
        out.push(prev);
    }
    out
}

pub fn parse_sink_id_by_name(short_sinks: &str, name: &str) -> Option<u32> {
    for line in short_sinks.lines() {
        let mut cols = line.split_whitespace();
        let Some(id_str) = cols.next() else {
            continue;
        };
        let Some(sink_name) = cols.next() else {
            continue;
        };
        if sink_name == name
            && let Ok(id) = id_str.parse::<u32>()
        {
            return Some(id);
        }
    }
    None
}

pub struct PipeWireRouter {
    pub hardware_sink: String,
    module_id: String,
    virtual_sink_id: Option<u32>,
    moved_inputs: HashMap<u32, String>,
    restored: bool,
}

impl PipeWireRouter {
    pub fn start() -> Result<Self, String> {
        let mut hardware_sink = run_pactl(&["get-default-sink"])?.trim().to_owned();
        if hardware_sink.is_empty() || hardware_sink == VIRTUAL_SINK_NAME {
            let short = run_pactl(&["list", "short", "sinks"])?;
            hardware_sink = short
                .lines()
                .filter_map(|l| l.split_whitespace().nth(1))
                .find(|&n| n != VIRTUAL_SINK_NAME)
                .ok_or_else(|| "no hardware audio sink found via pactl".to_owned())?
                .to_owned();
        }

        // Remove stale senselpad_fx module if one somehow survived an abrupt SIGKILL earlier
        if let Ok(short) = run_pactl(&["list", "short", "sinks"])
            && parse_sink_id_by_name(&short, VIRTUAL_SINK_NAME).is_some()
            && let Ok(mods) = run_pactl(&["list", "short", "modules"])
        {
            for line in mods.lines() {
                if line.contains(VIRTUAL_SINK_NAME)
                    && let Some(mid) = line.split_whitespace().next()
                {
                    let _ = run_pactl(&["unload-module", mid]);
                }
            }
        }

        let module_id = run_pactl(&[
            "load-module",
            "module-null-sink",
            &format!("sink_name={VIRTUAL_SINK_NAME}"),
            "sink_properties=device.description=SenselPad_Kaoss_FX",
            "rate=48000",
            "channels=2",
            "format=float32le",
        ])?
        .trim()
        .to_owned();

        let short = run_pactl(&["list", "short", "sinks"]).unwrap_or_default();
        let virtual_sink_id = parse_sink_id_by_name(&short, VIRTUAL_SINK_NAME);

        Ok(Self {
            hardware_sink,
            module_id,
            virtual_sink_id,
            moved_inputs: HashMap::new(),
            restored: false,
        })
    }

    /// Scan current PipeWire sink inputs and route any matching app into `senselpad_fx`.
    /// Returns display labels of currently attached streams.
    pub fn attach_matching(&mut self, filter: &AppFilter) -> Vec<String> {
        let Ok(raw) = run_pactl(&["list", "sink-inputs"]) else {
            return Vec::new();
        };
        let inputs = parse_sink_inputs(&raw);
        let mut attached = Vec::new();

        for si in inputs {
            if !filter.matches(&si) {
                continue;
            }
            if Some(si.sink_id) == self.virtual_sink_id {
                self.moved_inputs
                    .entry(si.id)
                    .or_insert_with(|| self.hardware_sink.clone());
                attached.push(si.display_label());
                continue;
            }
            if run_pactl(&["move-sink-input", &si.id.to_string(), VIRTUAL_SINK_NAME]).is_ok() {
                self.moved_inputs.insert(si.id, self.hardware_sink.clone());
                attached.push(si.display_label());
            }
        }

        attached
    }

    pub fn restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;

        // Also sweep any sink input still sitting on senselpad_fx back to hardware_sink
        if let (Some(vsid), Ok(raw)) = (self.virtual_sink_id, run_pactl(&["list", "sink-inputs"])) {
            for si in parse_sink_inputs(&raw) {
                if si.sink_id == vsid && !si.node_name.contains(CAPTURE_NODE_NAME) {
                    let _ =
                        run_pactl(&["move-sink-input", &si.id.to_string(), &self.hardware_sink]);
                }
            }
        }

        for (id, orig_sink) in &self.moved_inputs {
            let _ = run_pactl(&["move-sink-input", &id.to_string(), orig_sink]);
        }
        if !self.module_id.is_empty() {
            let _ = run_pactl(&["unload-module", &self.module_id]);
        }
    }
}

impl Drop for PipeWireRouter {
    fn drop(&mut self) {
        self.restore();
    }
}

fn run_pactl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("pactl")
        .args(args)
        .output()
        .map_err(|e| format!("failed to run pactl {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "pactl {} failed: {}",
            args.join(" "),
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pactl_sink_inputs_and_matches_spotify_safely() {
        let sample = "\
Sink Input #594
\tSink: 87
\tProperties:
\t\tapplication.name = \"speech-dispatcher-dummy\"
\t\tmedia.name = \"playback\"
\t\tnode.name = \"speech-dispatcher-dummy\"
Sink Input #3635
\tSink: 87
\tProperties:
\t\tmedia.name = \"Spotify\"
\t\tnode.name = \"spotify\"
\t\tapplication.name = \"Spotify\"
Sink Input #4000
\tSink: 87
\tProperties:
\t\tapplication.name = \"pw-cat\"
\t\tnode.name = \"senselpad_out\"
";
        let inputs = parse_sink_inputs(sample);
        assert_eq!(inputs.len(), 3);
        assert_eq!(inputs[1].id, 3635);
        assert_eq!(inputs[1].sink_id, 87);
        assert_eq!(inputs[1].app_name, "Spotify");

        let spotify_filter = AppFilter::App("spotify".to_owned());
        assert!(!spotify_filter.matches(&inputs[0]));
        assert!(spotify_filter.matches(&inputs[1]));
        assert!(!spotify_filter.matches(&inputs[2]));

        let all_filter = AppFilter::All;
        assert!(!all_filter.matches(&inputs[0]));
        assert!(all_filter.matches(&inputs[1]));
        assert!(!all_filter.matches(&inputs[2]));
    }

    #[test]
    fn parses_virtual_sink_id_from_short_sinks() {
        let short = "\
87\talsa_output.pci-0000_00_1f.3-platform-sof_sdw.HiFi__Speaker__sink\tPipeWire\ts32le 2ch 48000Hz\tRUNNING
199\tsenselpad_fx\tPipeWire\tfloat32le 2ch 48000Hz\tRUNNING
";
        assert_eq!(parse_sink_id_by_name(short, "senselpad_fx"), Some(199));
        assert_eq!(parse_sink_id_by_name(short, "missing"), None);
    }
}
