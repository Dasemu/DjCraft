//! `djcraft-cli timecode`: write the DjCraft timecode signal to a WAV file.

use clap::Subcommand;
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum TimecodeCmd {
    /// Write the signal as a 16-bit stereo WAV file (burn it to CD, play it from a media
    /// player or have it cut to vinyl). Commercial timecode records work in relative mode only.
    Generate {
        /// Length in minutes (up to 120).
        #[arg(long)]
        minutes: f64,
        /// Sample rate in Hz (44100 for CD).
        #[arg(long, default_value_t = 44_100)]
        rate: u32,
        /// WAV file to write.
        out: PathBuf,
    },
}

pub fn run(cmd: &TimecodeCmd) -> Result<(), String> {
    match cmd {
        TimecodeCmd::Generate { minutes, rate, out } => {
            let g = djcraft_session::dvs::generate_timecode(out, *minutes, *rate)?;
            println!(
                "{}: {:.2} min of DjCraft timecode at {} Hz ({} frames; the first {} s are the lead-in)",
                g.path, g.minutes, g.sample_rate, g.frames, g.lead_in_secs
            );
            Ok(())
        }
    }
}
