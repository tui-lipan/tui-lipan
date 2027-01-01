use super::*;
use crate::host::{NativeAlign, NativeFont, NativePrimitive, NativeRect, NativeSpan};
use crate::{
    capture::UnderlineStyle,
    host::{
        CellGrid, Cursor, Damage, ImagePixels, ImagePlacement, ImageRevision, ImageScene,
        ImageSourceKey, RecolorArea, RecolorKey, RecolorTable, RecoloringId, RegionId, SceneData,
        SourcePixels, Surface, SurfaceId,
    },
    render::{
        layout::Rect,
        style::{Modifier, Style},
    },
};
use std::rc::Rc;

const CELL: PixelSize = PixelSize {
    width: 8,
    height: 16,
};
const DEST: PixelRect = PixelRect {
    x: 8,
    y: 0,
    width: 16,
    height: 16,
};

struct Thumbnail;
impl SourcePixels for Thumbnail {
    fn pixels(&self) -> Option<ImagePixels<'_>> {
        ImagePixels::new(1, 1, 8, &[1, 2, 3, 255, 0, 0, 0, 0])
    }
}

fn capture() -> PaneFrame {
    let source = ImageSourceKey::new(7);
    let mut scene = SceneData::default();
    scene.sources.push((source, Rc::new(Thumbnail)));
    scene.regions.push(vec![DEST]);
    let key = RecolorKey(123);
    scene
        .recolors
        .push((key, Rc::new(Table::Channels(Arc::new([[80; 256]; 3])))));
    scene.recolorings.push(vec![RecolorArea {
        rect: PixelRect { width: 8, ..DEST },
        recolor: key,
    }]);
    scene.placements.push(ImagePlacement {
        source,
        revision: ImageRevision::new(0),
        source_rect: PixelRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        dest: DEST,
        visible: RegionId(0),
        plane: ImagePlane::AboveText,
        z: 0,
        recolored: Some(RecoloringId(0)),
    });
    let empty = SceneData::default();
    let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 2));
    buffer.put(
        0,
        0,
        "界",
        2,
        Style::new()
            .fg(to_cell_color(Color::Red))
            .add_modifier(Modifier::UNDERLINED),
    );
    buffer[(0, 0)].underline = UnderlineStyle::Curly;
    let mut base = Surface::whole(
        CellGrid::new(&buffer),
        Damage::Full,
        ImageScene::new(&scene),
        true,
        CELL,
    );
    let area = NativeRect::new(0.0, 0.0, 32.0, 16.0);
    let list = [NativePrimitive::Text {
        backdrop: Some(Color::Reset),
        rect: area.inset(0.25, 0.25),
        clip: area,
        text: "界ab".into(),
        color: Color::Rgb(160, 100, 60),
        font: NativeFont::Sans,
        size: 12.5,
        bold: false,
        italic: false,
        align: NativeAlign::Left,
        replace: Some(area),
        spans: vec![NativeSpan {
            start: 3,
            background: None,
            font: NativeFont::Mono,
            color: Color::White,
            bold: true,
            italic: false,
        }],
    }];
    base.primitives = &list;
    let mut overlay = Surface::whole(
        CellGrid::new(&buffer),
        Damage::Full,
        ImageScene::new(&empty),
        false,
        CELL,
    );
    let labels = [
        NativePrimitive::Contour {
            rect: area.inset(0., 2.),
            clip: area,
        },
        NativePrimitive::Label {
            rect: area,
            clip: area,
            offset_x: 2.,
            background: Color::Reset,
            footer: false,
            overlay: true,
        },
        NativePrimitive::Accent {
            rect: NativeRect::new(28., 0., 4., 16.),
            clip: area,
            fill: Color::Red,
            radius: 2.,
        },
    ];
    overlay.primitives = &labels;
    overlay.id = SurfaceId::new(1);
    overlay.opacity = 0.75;
    overlay.origin = PixelPoint { x: 3, y: -1 };
    overlay.backdrop = Some(BackdropTransform::Dim(0.5));
    overlay.shadow = Some(SurfaceShadow {
        offset_x: 1.,
        offset_y: 2.,
        blur: 4.,
        spread: 1.,
        color: Color::Black,
        opacity: 0.6,
    });
    let cursor = Cursor {
        surface: overlay.id,
        shape: Some(CursorShape::Bar),
        ..Cursor::new(2, 1)
    };
    PaneFrame::capture(&PresentationFrame {
        generation: 1,
        cell_size: CELL,
        surfaces: vec![base, overlay],
        cursor: Some(cursor),
        background: Some(Color::Rgb(100, 80, 40)),
    })
    .unwrap()
}

#[test]
fn desktop_panes_reconstruct_independent_layers_images_and_caret() {
    let frame = capture();
    let mut stream = Vec::new();
    frame.write_to(&mut stream).unwrap();
    frame.write_to(&mut stream).unwrap();
    let mut reader = &stream[..];
    let child = PaneFrame::read_from(&mut reader).unwrap();
    assert_eq!(child.size(), (4, 2));
    let cell = PixelSize {
        width: 16,
        height: 32,
    };
    let pane = child.prepare(cell, &[]);
    let origin = PixelPoint { x: 100, y: 100 };
    let clip = PixelRect {
        x: 100,
        y: 100,
        width: 50,
        height: 48,
    };
    let surfaces = pane.surfaces(origin, clip, cell, 1);
    let other = PaneFrame::read_from(&mut reader)
        .unwrap()
        .prepare(cell, &[]);
    assert!(reader.is_empty());
    let second = other.surfaces(origin, clip, cell, 2);
    assert_eq!(surfaces.len(), 2);
    let base = &surfaces[0];
    let overlay = &surfaces[1];
    let [
        NativePrimitive::Text {
            rect,
            clip: local_clip,
            backdrop,
            color,
            size,
            text,
            spans,
            ..
        },
    ] = base.primitives
    else {
        panic!("missing shaped line")
    };
    assert_eq!((*size, rect.x, local_clip.width), (25.0, 0.5, 64.0));
    assert_eq!(text, "界ab");
    assert_eq!(spans[0].start, 3);
    assert_eq!(spans[0].font, NativeFont::Mono);
    // A background-only backdrop preserves shaped foreground ink.
    assert_eq!(*color, Color::Rgb(160, 100, 60));
    let glyph = base.cells.cell(0, 0).unwrap();
    assert_eq!(glyph.symbol(), "界");
    assert_eq!(glyph.modifiers().underline, Some(UnderlineStyle::Curly));
    assert_eq!(glyph.fg(), Color::Red);
    assert_eq!(glyph.bg(), Color::Rgb(50, 40, 20));
    assert_eq!(*backdrop, Some(glyph.bg()));
    assert!(base.cells.cell(1, 0).unwrap().is_continuation());
    assert_eq!(overlay.origin, PixelPoint { x: 106, y: 98 });
    assert_eq!(overlay.opacity, 0.75);
    let [
        NativePrimitive::Contour { rect: body, .. },
        NativePrimitive::Label {
            offset_x,
            clip: label_clip,
            ..
        },
        NativePrimitive::Accent {
            rect: thumb,
            radius,
            ..
        },
    ] = overlay.primitives
    else {
        panic!("missing overlay chrome")
    };
    assert_eq!((body.y, *offset_x, label_clip.width), (4., 4., 64.));
    assert_eq!((thumb.x, thumb.width, *radius), (56., 8., 4.));
    assert_eq!(overlay.clip, clip);
    assert_eq!(overlay.shadow_clip, Some(clip));
    assert_eq!(overlay.shadow.unwrap().blur, 8.);
    assert_eq!(overlay.backdrop, None);
    assert_ne!(overlay.id, second[1].id);
    let cursor = pane.cursor(1).unwrap();
    assert_eq!(cursor.surface, overlay.id);
    assert_eq!(cursor.shape, Some(CursorShape::Bar));
    let image = base.images.placements()[0];
    assert_ne!(image.source, second[0].images.placements()[0].source);
    assert_eq!(
        image.dest,
        PixelRect {
            x: 16,
            y: 0,
            width: 32,
            height: 32
        }
    );
    assert_eq!(base.images.region(image.visible), &[image.dest]);
    // The image stays below the child modal. Its left half has a local
    // recolor, while its right half receives just the modal backdrop.
    let areas = base.images.recoloring(image.recolored.unwrap());
    assert_eq!(areas.len(), 2);
    let sample = |i: usize| {
        let recolor = base.images.recolor(areas[i].recolor).unwrap();
        let RecolorTable::Channels(rgb) = recolor.table() else {
            panic!("expected a channel map")
        };
        rgb[0][100]
    };
    assert_eq!(
        (areas[0].rect.x, areas[0].rect.width, sample(0)),
        (16, 16, 40)
    );
    assert_eq!(
        (areas[1].rect.x, areas[1].rect.width, sample(1)),
        (32, 16, 50)
    );
    let source = base.images.source(image.source).unwrap();
    assert_eq!(source.pixels().unwrap().data(), &[1, 2, 3, 255]);
}

#[test]
fn fractional_pane_zoom_preserves_shared_stroke_boundaries() {
    let mut child = capture();
    let band = |x, width| NativePrimitive::Box {
        rect: NativeRect::new(0., 8., 32., 16.),
        clip: NativeRect::new(x, 8., width, 16.),
        fill: Color::Reset,
        stroke: Some((Color::Red, 2.)),
        radius: 6.,
        replace: None,
    };
    child.layers[0].primitives = vec![band(0., 5.), band(5., 1.), band(6., 26.)];
    let cell = PixelSize {
        width: 12,
        height: 21,
    };
    let pane = child.prepare(cell, &[]);
    let surfaces = pane.surfaces(
        PixelPoint { x: 0, y: 0 },
        PixelRect {
            x: 0,
            y: 0,
            width: 48,
            height: 42,
        },
        cell,
        1,
    );
    let clips: Vec<_> = surfaces[0]
        .primitives
        .iter()
        .filter_map(|op| match op {
            NativePrimitive::Box { clip, .. } => {
                // Both labeled edges intersect a half-covered row.
                assert_eq!((clip.y, clip.y + clip.height), (10.5, 31.5));
                Some((clip.x.floor(), (clip.x + clip.width).ceil()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(clips, [(0., 8.), (8., 9.), (9., 48.)]);
}

#[test]
fn reject_oversized_truncated_and_inconsistent_frames() {
    let mut frame = capture();
    let mut bytes = Vec::new();
    frame.write_to(&mut bytes).unwrap();
    assert_eq!(
        PaneFrame::read_from(&bytes[..bytes.len() - 1])
            .unwrap_err()
            .kind(),
        io::ErrorKind::UnexpectedEof
    );
    bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        PaneFrame::read_from(bytes.as_slice()).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    // A forged byte offset in the middle of a character must not reach the shaper.
    if let NativePrimitive::Text { spans, .. } = &mut frame.layers[0].primitives[0] {
        spans[0].start = 1;
    }
    bytes.clear();
    frame.write_to(&mut bytes).unwrap();
    assert!(PaneFrame::read_from(bytes.as_slice()).is_err());
    if let NativePrimitive::Text { spans, .. } = &mut frame.layers[0].primitives[0] {
        spans[0].start = 3;
    }
    // A paragraph must refer only to text operations in its own layer.
    frame.layers[0].info.paragraphs = 1;
    frame.layers[0].paragraphs.push(Paragraph {
        first: 1,
        columns: 4,
        breaks: vec![(0, 0)],
    });
    bytes.clear();
    frame.write_to(&mut bytes).unwrap();
    assert!(PaneFrame::read_from(bytes.as_slice()).is_err());
    frame.layers[0].paragraphs.clear();
    frame.layers[0].info.paragraphs = 0;
    frame.layers[0].info.size = (1, 2); // A wide glyph must never wrap into the next row.
    bytes.clear();
    frame.write_to(&mut bytes).unwrap();
    assert!(PaneFrame::read_from(bytes.as_slice()).is_err());
    frame.layers[0].info.size = (4, 2);
    frame.layers[0].images[0].placement.recolors[0].1 = u16::MAX;
    bytes.clear();
    frame.write_to(&mut bytes).unwrap();
    assert!(PaneFrame::read_from(bytes.as_slice()).is_err());
    frame.layers[0].images[0].placement.recolors.clear();
    frame.layers[0].images[0].placement.width = u32::MAX;
    bytes.clear();
    frame.write_to(&mut bytes).unwrap();
    assert!(PaneFrame::read_from(bytes.as_slice()).is_err());
}
