use crate::{
    font::{Command, Font, Limits, Options},
    text,
};
fn u16_at(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
}
fn words(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}
/// An original, generated test font: one quadratic contour and one scaled
/// composite. No installed font, product asset, network or external credential.
fn fixture() -> Vec<u8> {
    let mut head = vec![0; 54];
    head[..4].copy_from_slice(&0x10000u32.to_be_bytes());
    u16_at(&mut head, 18, 1000);
    u16_at(&mut head, 50, 1);
    let mut hhea = vec![0; 36];
    hhea[..4].copy_from_slice(&0x10000u32.to_be_bytes());
    u16_at(&mut hhea, 4, 800);
    u16_at(&mut hhea, 6, (-200i16) as u16);
    u16_at(&mut hhea, 34, 4);
    let mut simple = words(&[1, 0, 0, 1000, 1000, 2, 0]);
    simple.extend([1, 0, 1]);
    simple.extend(words(&[0, 500, 500, 0, 1000, -1000]));
    let composite = words(&[-1, 10, -20, 510, 480, 11, 1, 10, -20, 8192]);
    let mut glyf = simple.clone();
    glyf.extend(&composite);
    let loca = [
        0,
        0,
        simple.len() as u32,
        glyf.len() as u32,
        glyf.len() as u32,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut cmap = vec![];
    cmap.extend(words(&[0, 1, 3, 10]));
    cmap.extend(12u32.to_be_bytes());
    cmap.extend(words(&[12, 0]));
    for v in [52u32, 0, 3, 32, 32, 3, 65, 65, 1, 86, 86, 2] {
        cmap.extend(v.to_be_bytes());
    }
    let tables = [
        (*b"cmap", cmap),
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", words(&[600, 0, 1000, 0, 600, 0, 250, 0])),
        (*b"loca", loca),
        (*b"maxp", vec![0, 0, 80, 0, 0, 4]),
    ];
    let mut bytes = vec![0; 12 + tables.len() * 16];
    bytes[..4].copy_from_slice(&0x10000u32.to_be_bytes());
    u16_at(&mut bytes, 4, tables.len() as u16);
    for (i, (tag, data)) in tables.into_iter().enumerate() {
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        let offset = bytes.len() as u32;
        let at = 12 + i * 16;
        bytes[at..at + 4].copy_from_slice(&tag);
        bytes[at + 8..at + 12].copy_from_slice(&offset.to_be_bytes());
        bytes[at + 12..at + 16].copy_from_slice(&(data.len() as u32).to_be_bytes());
        bytes.extend(data);
    }
    bytes
}
#[test]
fn real_font_bytes_preserve_contour_start_quadratics_and_composite_precision() {
    let bytes = fixture();
    let font = Font::new(&bytes, Options::default(), Limits::default()).unwrap();
    assert_eq!(font.units_per_em(), 1000);
    assert_eq!(
        font.glyphs("AV ")
            .unwrap()
            .iter()
            .map(|g| g.0)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(font.advance_width("AV ", 100.).unwrap(), 185.);
    let a = font.path("A", 10., 100., 100.).unwrap();
    assert_eq!(
        a,
        vec![
            Command::M { x: 110., y: 100. },
            Command::L { x: 10., y: 100. },
            Command::Q {
                x1: 60.,
                y1: 0.,
                x: 110.,
                y: 100.
            },
            Command::L { x: 110., y: 100. }
        ]
    );
    let v = font.path("V", 0., 0., 100.).unwrap();
    assert_eq!(v[0], Command::M { x: 51., y: 2. });
    assert_eq!(
        v[2],
        Command::Q {
            x1: 26.,
            y1: -48.,
            x: 51.,
            y: 2.
        }
    );
}
#[test]
fn text_width_keeps_utf16_spacing_and_greedy_fit() {
    let bytes = fixture();
    let font = Font::new(&bytes, Options::default(), Limits::default()).unwrap();
    assert_eq!(text::measure("😀", &font, 100., 0.1).unwrap(), 70.);
    let fit = text::fit(
        "AA AA",
        &font,
        &text::Options {
            max_width: 200.,
            max_height: None,
            initial_size: Some(100.),
            min_size: Some(20.),
            max_lines: Some(1.),
            letter_spacing: None,
        },
    )
    .unwrap();
    assert_eq!(fit.lines, vec!["AA AA"]);
    assert_eq!(fit.size, 47.);
}
#[test]
fn explicit_font_text_and_outline_budgets_reject_without_partial_output() {
    let bytes = fixture();
    let limits = Limits {
        max_font_bytes: bytes.len() - 1,
        ..Limits::default()
    };
    assert!(Font::new(&bytes, Options::default(), limits).is_err());
    let font = Font::new(
        &bytes,
        Options::default(),
        Limits {
            max_text_codepoints: 1,
            ..Limits::default()
        },
    )
    .unwrap();
    assert!(font.path("AA", 0., 0., 72.).is_err());
    let font = Font::new(
        &bytes,
        Options::default(),
        Limits {
            max_outline_commands: 3,
            ..Limits::default()
        },
    )
    .unwrap();
    assert!(font.path("A", 0., 0., 72.).is_err());
}
#[test]
fn corrupt_locations_and_truncated_contours_do_not_return_success() {
    let mut bytes = fixture();
    let face = ttf_parser::Face::parse(&bytes, 0).unwrap();
    let glyf = face
        .raw_face()
        .table(ttf_parser::Tag::from_bytes(b"glyf"))
        .unwrap();
    let start = glyf.as_ptr() as usize - bytes.as_ptr() as usize;
    bytes[start + 12] = 0xff;
    bytes[start + 13] = 0xff;
    let font = Font::new(&bytes, Options::default(), Limits::default()).unwrap();
    assert!(font.path("A", 0., 0., 72.).is_err());
    assert!(Font::new(&[0; 20], Options::default(), Limits::default()).is_err());
}

#[test]
fn tracked_positions_count_spaces_and_only_inter_glyph_gaps() {
    let bytes = fixture();
    let font = Font::new(&bytes, Options::default(), Limits::default()).unwrap();
    assert_eq!(font.tracked_width("", 100., 5.).unwrap(), 0.);
    assert_eq!(font.tracked_width("A", 100., 5.).unwrap(), 100.);
    assert_eq!(font.tracked_width("A V", 100., -2.5).unwrap(), 180.);
    let mut expected = font.path("A", 10., 100., 100.).unwrap();
    expected.extend(font.path("V", 130., 100., 100.).unwrap());
    assert_eq!(
        font.tracked_path("A V", 10., 100., 100., -2.5).unwrap(),
        expected
    );
    assert_eq!(
        font.tracked_path("AV", 10., 100., 100., 0.).unwrap(),
        font.path("AV", 10., 100., 100.).unwrap()
    );
}

#[test]
fn tracked_lines_share_the_outline_budget_and_reject_invalid_metrics() {
    let bytes = fixture();
    let font = Font::new(
        &bytes,
        Options::default(),
        Limits {
            max_outline_commands: 4,
            ..Limits::default()
        },
    )
    .unwrap();
    assert!(font.tracked_path("A", 0., 0., 12., 1.).is_ok());
    assert!(font.tracked_path("AA", 0., 0., 12., 1.).is_err());
    assert!(font.tracked_path("A", 0., 0., 12., f64::NAN).is_err());
    assert!(font.tracked_width("AA", f64::MAX, 0.).is_err());
    assert!(font.tracked_path("A", f64::MAX, 0., f64::MAX, 0.).is_err());
    assert!(
        font.tracked_path("AA", f64::MAX, 0., 12., f64::MAX)
            .is_err()
    );
}
