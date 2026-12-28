//! What the letter of the format says and is easily missed: the colorant that leaves no mark, the
//! spaces called like the short names of inline images, masks that paint what they mask, functions of
//! many inputs, and masks too long to be kept whole.

use std::fmt::Write;

use h1_core::doc::Document;
use h1_render::Renderer;

const BACK: [u8; 3] = [102, 204, 51];
const BLUE: [u8; 3] = [0, 51, 255];

/// Draws a page of 100 × 100 points, one pixel each, over [`BACK`]. `extra` are its objects, from 5 on,
/// each a dictionary without its brackets and what its stream has, if it is one.
fn render(resources: &str, content: &str, extra: &[(&str, Option<&str>)]) -> Vec<[u8; 3]> {
    let content = format!(".4 .8 .2 rg 0 0 100 100 re f {content}");
    let mut pdf = format!(
        "%PDF-1.7\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 4 0 R/Resources<<{resources}>>>>endobj\n4 0 obj<</Length {}>>stream\n{content}\nendstream endobj\n",
        content.len()
    );
    for (i, (dict, data)) in extra.iter().enumerate() {
        match data {
            Some(d) => write!(pdf, "{} 0 obj<<{dict}/Length {}>>stream\n{d}\nendstream endobj\n", i + 5, d.len()),
            None => writeln!(pdf, "{} 0 obj<<{dict}>>endobj", i + 5),
        }
        .unwrap();
    }
    pdf.push_str("trailer<</Root 1 0 R>>\n%%EOF");
    let mut r = Renderer::new(Document::from_bytes(pdf.into_bytes()).unwrap());
    let img = r.render(0, 100, None).unwrap();
    img.rgb.as_chunks::<3>().0.to_vec()
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2)
}

fn at(px: &[[u8; 3]], x: usize, y: usize) -> [u8; 3] {
    px[(99 - y) * 100 + x]
}

/// A tint transform that gives blue whatever it is given.
const TO_BLUE: &str = "<</FunctionType 2/Domain[0 1]/C0[0 .2 1]/C1[0 .2 1]/N 1>>";

#[test]
fn the_colorant_none_leaves_no_mark() {
    let spaces = format!("/ColorSpace<</None[/Separation/None/DeviceRGB{TO_BLUE}]/Some[/Separation/Some/DeviceRGB{TO_BLUE}]/Palette[/Indexed[/Separation/None/DeviceRGB{TO_BLUE}]0<ff>]>>");
    let rest = "/Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica-Bold>>>>/XObject<</I 5 0 R/P 6 0 R/M 7 0 R>>/Shading<</S<</ShadingType 2/ColorSpace/@/Coords[0 0 100 0]/Extend[true true]/Function<</FunctionType 2/Domain[0 1]/C0[1]/C1[1]/N 1>>>>>>";
    let image = "/Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/Filter/ASCIIHexDecode/ColorSpace";
    let draw = |name: &str, content: &str| {
        let res = format!("{spaces}{}", rest.replace("/@", &format!("[/Separation/{name}/DeviceRGB{TO_BLUE}]")));
        let one = format!("{image}[/Separation/{name}/DeviceRGB{TO_BLUE}]");
        let two = format!("{image}[/Indexed[/Separation/{name}/DeviceRGB{TO_BLUE}]0<ff>]");
        let mask = "/Type/XObject/Subtype/Image/ImageMask true/Width 1/Height 1/BitsPerComponent 1/Filter/ASCIIHexDecode";
        render(&res, &content.replace('@', name), &[(&one, Some("ff>")), (&two, Some("00>")), (mask, Some("00>"))])
    };
    for content in [
        "/@ cs 1 scn 0 0 100 100 re f",
        // The colour a space begins with, too.
        "/@ cs 0 0 100 100 re f",
        "/@ CS 1 SCN 100 w 0 50 m 100 50 l S",
        "/@ cs /@ CS 1 scn 1 SCN 9 w 0 0 100 100 re B",
        "/@ cs 1 scn BT /F 400 Tf -30 -90 Td (I) Tj ET",
        "/@ cs 1 scn 100 0 0 100 0 0 cm /M Do",
        "100 0 0 100 0 0 cm /I Do",
        "100 0 0 100 0 0 cm /P Do",
        "/S sh",
    ] {
        assert!(near(at(&draw("Some", content), 50, 50), BLUE), "{content}");
        assert!(draw("None", content).iter().all(|&p| near(p, BACK)), "{content}");
    }
    // It is forgotten with the next colour.
    let px = draw("None", "/None cs 1 scn 0 0 50 100 re f 0 .2 1 rg 50 0 50 100 re f /None cs /DeviceRGB cs 0 .2 1 sc 0 0 9 100 re f");
    assert!(near(at(&px, 30, 50), BACK) && near(at(&px, 70, 50), BLUE) && near(at(&px, 4, 50), BLUE));
}

#[test]
fn short_names_are_for_inline_images() {
    let own = format!("[/Separation/Some/DeviceRGB{TO_BLUE}]");
    let named = format!("/ColorSpace<</RGB {own}/G {own}/CMYK {own}>>");
    let paint = "/RGB cs 1 scn 0 0 30 100 re f /G cs 1 scn 30 0 30 100 re f /CMYK cs 1 scn 60 0 40 100 re f";
    assert!(render(&named, paint, &[]).iter().all(|&p| near(p, BLUE)));
    // With nothing called so they are taken for what they nearly say.
    let px = render("", "/RGB cs 0 .2 1 sc 0 0 50 100 re f /G cs 1 sc 50 0 50 100 re f", &[]);
    assert!(near(at(&px, 20, 50), BLUE) && near(at(&px, 70, 50), [255; 3]));
    let inline = "q 100 0 0 100 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /RGB /F /AHx ID 0033ff> EI Q";
    let palette = "q 100 0 0 100 0 0 cm BI /W 1 /H 1 /BPC 8 /CS [/I /RGB 0 <0033ff>] /F /AHx ID 00> EI Q";
    for c in [inline, palette] {
        for res in ["", &named] {
            assert!(render(res, c, &[]).iter().all(|&p| near(p, BLUE)), "{c} {res}");
        }
    }
}

#[test]
fn a_mask_may_paint_what_it_masks() {
    let form = "/Type/XObject/Subtype/Form/BBox[0 0 100 100]";
    let res = "/XObject<</F 5 0 R>>/ExtGState<</G<</SMask<</S/Alpha/G 6 0 R>>>>>>";
    let ink = "0 .2 1 rg 10 10 80 80 re f";
    let mask = format!("{form}/Group<</S/Transparency>>/Resources<</XObject<</F 5 0 R>>/ExtGState<</A<</ca .5>>>>>>");
    let px = render(res, "/G gs /F Do", &[(&format!("{form}/Resources<<>>"), Some(ink)), (&mask, Some("/A gs /F Do"))]);
    assert!(near(at(&px, 50, 50), [51, 128, 153]), "{:?}", at(&px, 50, 50));
    assert!(near(at(&px, 4, 50), BACK));
    // This one does need itself: it ends, and what is asked first is there.
    let loops = format!("{form}/Resources<<{res}>>");
    let px = render(res, "/F Do", &[(&loops, Some(&format!("/G gs {ink}"))), (&mask, Some("/F Do"))]);
    assert!(near(at(&px, 4, 50), BACK));
}

#[test]
fn a_mask_of_very_many_marks_keeps_its_backdrop() {
    let form = "/Type/XObject/Subtype/Form/BBox[0 0 100 100]/Group<</S/Transparency/CS/DeviceGray/I true>>";
    let state = |bc: &str| format!("/ExtGState<</G<</SMask<</S/Luminosity{bc}/G 5 0 R>>>>>>");
    // More than a tape holds, one by one, all within the middle.
    let marks = |ink: &str| (0..140_000).fold(format!("{ink} g\n"), |mut s, i| {
        writeln!(s, "{} {} 2 2 re f", 30 + i * 7 % 39, 30 + i * 11 % 37).unwrap();
        s
    });
    // On a page this small a mask is painted at once: a larger one is recorded.
    let page = "/G gs 0 .2 1 rg 0 0 100 100 re f";
    for (bc, ink, inside, outside) in [("/BC[1]", "0", BACK, BLUE), ("", "1", BLUE, BACK)] {
        let content = format!(".4 .8 .2 rg 0 0 100 100 re f {page}");
        let m = marks(ink);
        let pdf = format!("%PDF-1.7\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 4 0 R/Resources<<{}>>>>endobj\n4 0 obj<</Length {}>>stream\n{content}\nendstream endobj\n5 0 obj<<{form}/Length {}>>stream\n{m}\nendstream endobj\ntrailer<</Root 1 0 R>>\n%%EOF", state(bc), content.len(), m.len());
        let mut r = Renderer::new(Document::from_bytes(pdf.into_bytes()).unwrap());
        for side in [100usize, 700] {
            let img = r.render(0, side as u32, None).unwrap();
            let px = img.rgb.as_chunks::<3>().0;
            let at = |x: usize, y: usize| px[y * side / 100 * side + x * side / 100];
            assert!(near(at(50, 50), inside) && near(at(10, 50), outside), "{bc} {side}: {:?} {:?}", at(50, 50), at(10, 50));
        }
    }
}

#[test]
fn a_function_of_many_inputs_goes_from_sample_to_sample() {
    // Two samples to each of thirteen inputs, and each the mean of its corner: so is what lies between.
    let data: String = (0..1u32 << 13).map(|i| format!("{:02x}", (i.count_ones() as f64 / 13.0 * 255.0).round() as u8)).collect::<String>() + ">";
    let dict = format!("/FunctionType 0/Domain[{}]/Range[0 1]/Size[{}]/BitsPerSample 8/Filter/ASCIIHexDecode", "0 1 ".repeat(13), "2 ".repeat(13));
    let names: String = (0..13).map(|i| format!("/T{i}")).collect();
    let res = format!("/ColorSpace<</C[/DeviceN[{names}]/DeviceGray 5 0 R]>>");
    for tints in [[0.5; 13], [0.2, 0.9, 0.4, 0.0, 1.0, 0.7, 0.35, 0.6, 0.15, 0.8, 0.45, 0.55, 0.3], [1.0; 13], [0.0; 13]] {
        let list: Vec<String> = tints.iter().map(|t| t.to_string()).collect();
        let px = render(&res, &format!("/C cs {} scn 0 0 100 100 re f", list.join(" ")), &[(&dict, Some(&data))]);
        let want = (tints.iter().sum::<f64>() / 13.0 * 255.0).round() as u8;
        assert!(px.iter().all(|&p| near(p, [want; 3])), "{tints:?}: {:?}, {want}", px[0]);
    }
}
