// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Shapes that share a border: each takes its own part of the pixels on it.

use h1_core::doc::Document;
use h1_render::{Fine, Renderer};

/// Draws a page of 100 × 100 points, one pixel each, and gives the colour of the pixel at `(x, y)`
/// counted from the lower left corner.
fn render(content: &str) -> impl Fn(usize, usize) -> [u8; 3] + use<> {
    let pdf = format!(
        "%PDF-1.7
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 4 0 R/Resources<</ExtGState<</Half<</ca .5>>>>>>>>endobj
4 0 obj<</Length {}>>stream
{content}
endstream endobj
trailer<</Root 1 0 R>>
%%EOF",
        content.len(),
    );
    let mut renderer = Renderer::new(Document::from_bytes(pdf.into_bytes()).unwrap());
    renderer.fine = Fine::Never;
    let image = renderer.render(0, 100, None).unwrap();
    let (w, h, rgb) = (image.width, image.height, image.rgb);
    move |x, y| {
        let at = ((h - 1 - y) * w + x) * 3;
        [rgb[at], rgb[at + 1], rgb[at + 2]]
    }
}

#[test]
fn nothing_shows_between_touching_shapes() {
    // Side by side, one on top of the other, and along a slope.
    for content in [
        "0 0 50.5 100 re f 50.5 0 49.5 100 re f",
        "0 0 100 30.25 re f 0 30.25 100 69.75 re f",
        "0 0 m 100 0 l 100 37 l f 0 0 m 100 37 l 100 100 l 0 100 l f",
        "0 0 m 10 0 l 30 100 l 0 100 l f 10 0 m 100 0 l 100 100 l 30 100 l f",
    ] {
        let at = render(content);
        for y in 0..100 {
            for x in 0..100 {
                assert_eq!(at(x, y), [0, 0, 0], "{content}: {x}, {y}");
            }
        }
    }
}

#[test]
fn touching_colours_mix_by_their_parts() {
    let at = render("1 0 0 rg 0 0 50.25 100 re f 0 0 1 rg 50.25 0 49.75 100 re f");
    assert_eq!(at(49, 50), [255, 0, 0]);
    assert_eq!(at(50, 50), [64, 0, 191]);
    assert_eq!(at(51, 50), [0, 0, 255]);
    // The one on the right first.
    let at = render("0 0 1 rg 50.25 0 49.75 100 re f 1 0 0 rg 0 0 50.25 100 re f");
    assert_eq!(at(50, 50), [64, 0, 191]);
}

#[test]
fn a_tint_laid_in_strips_is_even() {
    let mut content = String::from("/Half gs ");
    for i in 0..30 {
        content += &format!("{} 0 3.3 100 re f ", i as f64 * 3.3);
    }
    let at = render(&content);
    for x in 0..99 {
        // Half of white is between two values.
        assert!([[127; 3], [128; 3]].contains(&at(x, 50)), "{x}: {:?}", at(x, 50));
    }
}

#[test]
fn edges_that_do_not_face_each_other_are_no_border() {
    // The same shape twice, whose half pixels add up to one: a quarter of the paper still shows.
    let at = render("0 0 50.5 100 re f 0 0 50.5 100 re f");
    assert_eq!(at(50, 50), [64, 64, 64]);
    let at = render("0 0 100 50.5 re f 0 0 100 50.5 re f");
    assert_eq!(at(50, 50), [64, 64, 64]);
}

#[test]
fn paint_between_two_shapes_undoes_their_border() {
    let at = render("1 0 0 rg 0 0 50.5 100 re f 0 1 0 rg 40 0 20 100 re f 0 0 1 rg 50.5 0 49.5 100 re f");
    assert_eq!(at(50, 50), [0, 128, 128]);
}

#[test]
fn borders_under_many_coats_are_the_same() {
    // So many coats are laid from the front to the back.
    let round = "0 1 0 rg 0 0 30.5 100 re f 30.5 0 69.5 100 re f 1 0 0 rg 0 0 50.25 100 re f 0 0 1 rg 50.25 0 49.75 100 re f ";
    let at = render(&round.repeat(40));
    for y in [3, 50, 97] {
        assert_eq!([at(30, y), at(49, y), at(50, y), at(51, y)], [[255, 0, 0], [255, 0, 0], [64, 0, 191], [0, 0, 255]]);
    }
}

/// Lo que sale de `content` con un patrón de mosaico oscuro, `/T`, y un degradado oscuro, `/S`.
fn patterned(content: &str) -> Vec<u8> {
    let pdf = format!(
        "%PDF-1.7
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 4 0 R/Resources<</Pattern<</T 5 0 R/S 6 0 R>>>>>>endobj
4 0 obj<</Length {}>>stream
{content}
endstream endobj
5 0 obj<</PatternType 1/PaintType 1/TilingType 1/BBox[0 0 7 7]/XStep 7/YStep 7/Resources<<>>/Length 48>>stream
0.1 g 0 0 7 7 re f 0.2 0 0 rg 2 2 3 3 re f     
endstream endobj
6 0 obj<</PatternType 2/Shading<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 100 100]/Extend[true true]/Function<</FunctionType 2/Domain[0 1]/C0[0 0 0.2]/C1[0 0.2 0]/N 1>>>>>>endobj
trailer<</Root 1 0 R>>
%%EOF",
        content.len(),
    );
    Renderer::new(Document::from_bytes(pdf.into_bytes()).unwrap()).render(0, 200, None).unwrap().rgb
}

/// Dos patrones, dos degradados, o un patrón y un color que se tocan no dejan ver el papel: comparten
/// borde igual que dos colores.
#[test]
fn nothing_shows_between_touching_patterns() {
    let left = "-9 -9 m 40 -9 l 61.3 109 l -9 109 l h f";
    let right = "109 -9 m 40 -9 l 61.3 109 l 109 109 l h f";
    for (a, b) in [("/Pattern cs /T scn", "/Pattern cs /T scn"), ("/Pattern cs /S scn", "/Pattern cs /S scn"), ("/Pattern cs /T scn", "0.1 g"), ("0.1 g", "/Pattern cs /S scn")] {
        let rgb = patterned(&format!("{a} {left} {b} {right}"));
        let lightest = *rgb.iter().max().unwrap();
        assert!(lightest <= 56, "{a} | {b}: {lightest}");
    }
}
