// Width, height and video budget in kb/s. Audio is shared by all renditions.
pub const VIDEO: [(u32, u32, u32); 6] = [
    (256, 144, 72),
    (426, 240, 202),
    (640, 360, 402),
    (854, 480, 802),
    (1280, 720, 1752),
    (1920, 1080, 3952),
];
