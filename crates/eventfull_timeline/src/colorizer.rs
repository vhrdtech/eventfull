use bitfield_struct::bitfield;
use egui::Color32;

#[bitfield(u32, order = Msb)]
pub struct GenericTrackFlags {
    #[bits(27)]
    _reserved: u32,

    pub trace: bool,
    pub debug: bool,
    pub info: bool,
    pub warn: bool,
    pub error: bool,
}

impl GenericTrackFlags {
    pub fn color(&self) -> Color32 {
        if self.error() {
            Color32::RED
        } else if self.warn() {
            Color32::YELLOW
        } else if self.info() {
            Color32::LIGHT_GREEN
        } else if self.debug() {
            Color32::LIGHT_BLUE
        } else if self.trace() {
            Color32::PURPLE
        } else {
            Color32::GRAY
        }
    }
}

pub(crate) fn standard_track_colors(flags: u32) -> Color32 {
    let flags = GenericTrackFlags::from_bits(flags);
    flags.color()
}
