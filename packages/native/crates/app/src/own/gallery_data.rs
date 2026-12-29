//! The schemes of the gallery: ten colours each for dark and light, the rest derived.

use crate::own::tint::Vision;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Neutral,
    Colourful,
    HighContrast,
    /// Statuses stay apart in the kinds of colour blindness listed in `safe`.
    Safe,
}

pub struct Entry {
    pub id: &'static str,
    pub name: &'static str,
    pub line: &'static str,
    pub kind: Kind,
    pub safe: &'static [Vision],
    /// Window, text, main action, edits, active, reading, web, attention, error, commands.
    pub dark: [u32; 10],
    pub light: [u32; 10],
}

#[rustfmt::skip]
pub const ENTRIES: &[Entry] = &[
    Entry {
        id: "riverstone", name: "Riverstone", kind: Kind::Neutral, safe: &[],
        line: "Cool grey with quiet marks.",
        dark: [0x171a1d, 0xe2e5e8, 0xe2e5e8, 0x8ac997, 0xa9d7ff, 0x8bc3e1, 0xb9a5e1, 0xddb874, 0xe68b81, 0xbea692],
        light: [0xf5f7f9, 0x191d22, 0x191d22, 0x347144, 0x2d5c82, 0x316782, 0x655188, 0x805f15, 0x96443c, 0x745e4c],
    },
    Entry {
        id: "oatmeal", name: "Oatmeal", kind: Kind::Neutral, safe: &[],
        line: "Warm grey, easy for long evenings.",
        dark: [0x1d1a17, 0xe8e4dd, 0xe8e4dd, 0x8ac997, 0x90e2e1, 0x8bc3e1, 0xb9a5e1, 0xddb874, 0xe68b81, 0xbea59c],
        light: [0xf7f4ef, 0x26201c, 0x26201c, 0x326f42, 0x026565, 0x316782, 0x655188, 0x7f5d13, 0x96443c, 0x745d56],
    },
    Entry {
        id: "letterpress", name: "Letterpress", kind: Kind::Neutral, safe: &[],
        line: "Paper and print. Cream page, brown black type.",
        dark: [0x181410, 0xe4dece, 0xfca48d, 0x87ca95, 0xaed5ff, 0x88c4e4, 0xbaa4e4, 0xdfb76f, 0xe9897f, 0xbfa590],
        light: [0xf6f0e1, 0x281d15, 0x914330, 0x2b6d3d, 0x305b86, 0x2b6783, 0x66508a, 0x7e5b05, 0x98413a, 0x735c48],
    },
    Entry {
        id: "blueblack", name: "Blue black ink", kind: Kind::Neutral, safe: &[],
        line: "The colour of a fountain pen on white.",
        dark: [0x0b111a, 0xdce2e9, 0x9bbeff, 0x87ca95, 0xb3d4ff, 0x88c4e4, 0xbaa4e4, 0xdfb76f, 0xe9897f, 0xbfa590],
        light: [0xfafbfd, 0x131f35, 0x3e5c96, 0x317343, 0x31598b, 0x2c6884, 0x66508a, 0x835f09, 0x98413a, 0x755e4a],
    },
    Entry {
        id: "unlit", name: "Unlit", kind: Kind::Neutral, safe: &[],
        line: "True black, for OLED screens.",
        dark: [0x000000, 0xdedede, 0xdedede, 0x7ccd8e, 0xafd5fe, 0x7dc5eb, 0xbca1ed, 0xe4b65c, 0xf38277, 0xc2a48b],
        light: [0xffffff, 0x161616, 0x161616, 0x21763c, 0x125a98, 0x1a698a, 0x684d92, 0x835f03, 0xa13832, 0x785d46],
    },
    Entry {
        id: "pumice", name: "Pumice", kind: Kind::Neutral, safe: &[],
        line: "A mid grey window with less glare.",
        dark: [0x2a2a2c, 0xecedef, 0xecedef, 0x8ec899, 0xbcd1fe, 0x8fc3df, 0xb9a6de, 0xdbb879, 0xe48f85, 0xbda693],
        light: [0xe5e6e9, 0x19191c, 0x19191c, 0x2e663c, 0x435782, 0x2e6079, 0x645184, 0x745510, 0x90443d, 0x6b5746],
    },
    Entry {
        id: "draughting", name: "Drafting film", kind: Kind::Neutral, safe: &[],
        line: "Grey with a hint of green, like tracing film.",
        dark: [0x181d1b, 0xe0e6e3, 0x90cdb7, 0x8ac997, 0x99e1db, 0x8bc3e1, 0xb9a5e1, 0xddb874, 0xe68b81, 0xbea692],
        light: [0xeff5f2, 0x19211e, 0x2f6a57, 0x326f42, 0x176561, 0x316782, 0x655188, 0x7f5d13, 0x96443c, 0x745e4c],
    },
    Entry {
        id: "cedar", name: "Cedar shade", kind: Kind::Colourful, safe: &[],
        line: "Deep woodland green with a resin accent.",
        dark: [0x0b1a10, 0xdde4d8, 0xf9a870, 0x7ccd8e, 0xbbe26e, 0x7dc5eb, 0xbca1ed, 0xe4b65c, 0xf38277, 0xc2a48b],
        light: [0xf1f6ed, 0x112418, 0x8f4802, 0x1c7239, 0x4a6203, 0x1a698a, 0x684d92, 0x815d04, 0xa13832, 0x785d46],
    },
    Entry {
        id: "kelp", name: "Kelp bed", kind: Kind::Colourful, safe: &[],
        line: "Olive water and bright fronds.",
        dark: [0x16190b, 0xe4e5d0, 0xb6c963, 0x7ccd8e, 0x4aebeb, 0x7dc5eb, 0xbca1ed, 0xe4b65c, 0xf38277, 0xc2a48b],
        light: [0xf4f5e4, 0x1f2410, 0x596504, 0x1b7138, 0x026565, 0x1a698a, 0x684d92, 0x815d04, 0xa13832, 0x785d46],
    },
    Entry {
        id: "claypot", name: "Clay pot", kind: Kind::Colourful, safe: &[],
        line: "Fired earth with a cool glaze.",
        dark: [0x211511, 0xeee2d9, 0xffa37f, 0x7ccd8e, 0x79e5eb, 0x7dc5eb, 0xbca1ed, 0xe4b65c, 0xf38277, 0xc2a48b],
        light: [0xfcf1eb, 0x331e18, 0x94421f, 0x1b7138, 0x016569, 0x1a698a, 0x684d92, 0x7f5c02, 0xa13832, 0x785d46],
    },
    Entry {
        id: "plumjam", name: "Plum jam", kind: Kind::Colourful, safe: &[],
        line: "Dark fruit and cream.",
        dark: [0x220e1c, 0xf4e3e3, 0xfd97d2, 0x7ccd8e, 0xf2b9ff, 0x7dc5eb, 0xa9a6fa, 0xe4b65c, 0xf38277, 0xc2a48b],
        light: [0xfcf1f6, 0x35182c, 0x91366f, 0x1b7138, 0x773b84, 0x1a698a, 0x58519e, 0x815d04, 0xa13832, 0x785d46],
    },
    Entry {
        id: "harbour", name: "Harbour night", kind: Kind::Colourful, safe: &[],
        line: "Navy water with sodium lamps.",
        dark: [0x0a172a, 0xdbe6f0, 0xf3ae58, 0x7ccd8e, 0x80e1fe, 0x88c0f9, 0xbca1ed, 0xdcbb50, 0xf38277, 0xc2a48b],
        light: [0xeef6fd, 0x10223c, 0x825100, 0x1c7239, 0x066278, 0x2f6397, 0x684d92, 0x796102, 0xa13832, 0x785d46],
    },
    Entry {
        id: "glasshouse", name: "Glasshouse", kind: Kind::Colourful, safe: &[],
        line: "Mint panes and wet leaves.",
        dark: [0x091e19, 0xddece6, 0x6cd5b3, 0x70cda2, 0x9ee78e, 0x7dc5eb, 0xbca1ed, 0xe4b65c, 0xf38277, 0xc2a48b],
        light: [0xecf9f4, 0x072a26, 0x046e55, 0x07734e, 0x23690d, 0x1a698a, 0x684d92, 0x825e01, 0xa13832, 0x785d46],
    },
    Entry {
        id: "marmalade", name: "Marmalade", kind: Kind::Colourful, safe: &[],
        line: "Toast brown with orange peel.",
        dark: [0x1f150c, 0xf0e7d6, 0xffa65f, 0x7ccd8e, 0xd3d979, 0x7dc5eb, 0xbca1ed, 0xf5ae4b, 0xf38277, 0xc2a48b],
        light: [0xfcf4e5, 0x362113, 0x8c4a02, 0x1c7239, 0x5a5d04, 0x1a698a, 0x684d92, 0x8a5901, 0xa13832, 0x785d46],
    },
    Entry {
        id: "heather", name: "Heather moor", kind: Kind::Colourful, safe: &[],
        line: "Muted violet hills under grey cloud.",
        dark: [0x1e1926, 0xe6e3ed, 0xd0aafc, 0x7ccd8e, 0xfeb4f7, 0x7dc5eb, 0xb0a4f8, 0xe4b65c, 0xf38277, 0xc2a48b],
        light: [0xf5f2fa, 0x271f35, 0x6e4993, 0x1b7138, 0x7c3b77, 0x1a698a, 0x5e4f9c, 0x7f5c02, 0xa13832, 0x785d46],
    },
    Entry {
        id: "rainbarrel", name: "Rain barrel", kind: Kind::Colourful, safe: &[],
        line: "Blue green steel after a storm.",
        dark: [0x0e1f23, 0xdae7e9, 0x71cfd9, 0x7ccd8e, 0x7ee7d9, 0x82c2f7, 0xbca1ed, 0xe4b65c, 0xf38277, 0xc2a48b],
        light: [0xebf6f7, 0x0b252d, 0x006b74, 0x1b7138, 0x04665e, 0x266595, 0x684d92, 0x815d04, 0xa13832, 0x785d46],
    },
    Entry {
        id: "beetroot", name: "Beetroot", kind: Kind::Colourful, safe: &[],
        line: "Near black red with rose marks.",
        dark: [0x210b0e, 0xf1e2e2, 0xfe9ead, 0x7ccd8e, 0xfebad9, 0x7dc5eb, 0xbca1ed, 0xe4b65c, 0xf7806a, 0xc2a48b],
        light: [0xfdf2f2, 0x37151c, 0x9f2d4a, 0x1c7239, 0x873761, 0x1a698a, 0x684d92, 0x815d04, 0xa43522, 0x785d46],
    },
    Entry {
        id: "brasswind", name: "Brass band", kind: Kind::Colourful, safe: &[],
        line: "Charcoal, brass and red velvet.",
        dark: [0x17150f, 0xeae6d8, 0xd9bb5c, 0x7ccd8e, 0xbce177, 0x7dc5eb, 0xbca1ed, 0xf3ae58, 0xf38277, 0xc2a48b],
        light: [0xf8f5e7, 0x231f13, 0x715b00, 0x1c7239, 0x4a6203, 0x1a698a, 0x684d92, 0x8b5804, 0xa13832, 0x785d46],
    },
    Entry {
        id: "lantern", name: "Lantern", kind: Kind::HighContrast, safe: &[],
        line: "High contrast. Black night, one warm light.",
        dark: [0x000000, 0xffffff, 0xe3b90c, 0x74cf8a, 0xd5db35, 0x75c6ef, 0xbd9ff3, 0xffa753, 0xff8e82, 0xcaa98d],
        light: [0xffffff, 0x000000, 0x524101, 0x014e20, 0x374a02, 0x024965, 0x53347e, 0x673903, 0x880f12, 0x5a3e24],
    },
    Entry {
        id: "noonday", name: "Noonday", kind: Kind::HighContrast, safe: &[],
        line: "High contrast. Deep blue marks and pure type.",
        dark: [0x020511, 0xffffff, 0x91c1ff, 0x74cf8a, 0x70e4fe, 0x75c6ef, 0xc3a5f9, 0xe8b54e, 0xfe978c, 0xcfae91],
        light: [0xffffff, 0x020511, 0x004386, 0x025021, 0x004b59, 0x044a66, 0x53347e, 0x5a4001, 0x8a1113, 0x5a3e24],
    },
    Entry {
        id: "kingfisher", name: "Kingfisher", kind: Kind::Safe, safe: &[Vision::Protan, Vision::Deutan],
        line: "Blue for good, orange for wrong. Made for red-green colour blindness.",
        dark: [0x0e141c, 0xe2e9ee, 0x80c5ff, 0x63b9fe, 0xb1e8fe, 0xb2defe, 0x9088f0, 0xf7cd3a, 0xf27636, 0xc4b4a3],
        light: [0xf8fafd, 0x131b26, 0x02629c, 0x0256a9, 0x001a58, 0x034670, 0x744fc0, 0x4d3803, 0xab4501, 0x695b4b],
    },
    Entry {
        id: "robin", name: "Robin", kind: Kind::Safe, safe: &[Vision::Tritan],
        line: "Teal against red. Made for blue-yellow colour blindness.",
        dark: [0x1b1414, 0xede6e5, 0xffa09c, 0x74e791, 0x93fef7, 0x65dfed, 0xd961d1, 0xffa47a, 0xfb5663, 0xc6aea6],
        light: [0xfcf7f6, 0x251a19, 0xa52932, 0x026337, 0x044043, 0x034a5b, 0xb11b9c, 0x753b07, 0xc9092e, 0x6a554e],
    },
    Entry {
        id: "halftone", name: "Halftone", kind: Kind::Safe, safe: &[Vision::Protan, Vision::Deutan, Vision::Tritan, Vision::Mono],
        line: "Every status has its own lightness, so it works with no colour at all.",
        dark: [0x0f0f0f, 0xeeeeee, 0xeeeeee, 0xaaeafe, 0xcdfcff, 0xb6e6ff, 0xac89e8, 0xf0b135, 0xe86545, 0xbeae9d],
        light: [0xfcfcfc, 0x121212, 0x121212, 0x01346b, 0x061543, 0x013450, 0x8244ba, 0x4e3602, 0xb83b07, 0x635546],
    },
    Entry {
        id: "roadmap", name: "Road map", kind: Kind::Safe, safe: &[Vision::Protan, Vision::Deutan, Vision::Tritan],
        line: "Colours that stay apart in every kind of colour blindness.",
        dark: [0x101b23, 0xe4edf0, 0x69cee6, 0x82ede6, 0xc8f9ff, 0x9fe3fe, 0xb977e7, 0xf2b036, 0xfa6153, 0xbeae9d],
        light: [0xf9f9f3, 0x131e28, 0x03697b, 0x003c5c, 0x00164e, 0x023b60, 0x9634b1, 0x4d3602, 0xc1291b, 0x635546],
    },
];
