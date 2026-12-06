//! Dev probe: load a SKED<n>.PSX + SKED<n>_L.PSX pair and report texturing.
//! Usage: psx_probe <SKEDn.PSX> <SKEDn_L.PSX> <out dir>
use parked_data::psx::PsxLibrary;
use parked_data::TextureLibrary;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let lib = PsxLibrary::from_path(&args[1])?;
    let tex = TextureLibrary::from_path(&args[2])?;
    let out = std::path::Path::new(&args[3]);
    println!("models {} texture names {} textures {}", lib.models.len(), lib.texture_names.len(), tex.textures().len());
    let (mut textured, mut found, mut faces) = (0, 0, 0);
    let mut colours = std::collections::BTreeMap::new();
    for m in &lib.models {
        for f in &m.faces {
            faces += 1;
            *colours.entry(f.colors[0]).or_insert(0) += 1;
            if let Some((i, _)) = f.texture {
                textured += 1;
                if lib.texture_names.get(i as usize).and_then(|n| tex.index_of(*n)).is_some() {
                    found += 1;
                }
            }
        }
    }
    println!("faces {faces} textured {textured} found {found}");
    let mut top: Vec<_> = colours.into_iter().collect();
    top.sort_by_key(|c| std::cmp::Reverse(c.1));
    println!("top colours {:?}", &top[..top.len().min(8)]);
    // Faces whose texel coordinates run past their texture.
    let mut over = 0;
    for (mi, m) in lib.models.iter().enumerate() {
        for f in &m.faces {
            let Some((ti, uv)) = f.texture else { continue };
            let Some(t) = lib.texture_names.get(ti as usize).and_then(|n| tex.index_of(*n)).map(|i| &tex.textures()[i]) else { continue };
            let n = if f.triangles.len() == 2 { 4 } else { 3 };
            let maxu = uv[..n].iter().map(|c| c[0]).max().unwrap();
            let maxv = uv[..n].iter().map(|c| c[1]).max().unwrap();
            if maxu as u16 >= t.width || maxv as u16 >= t.height {
                over += 1;
                if over <= 12 { println!("model {mi} tex {}x{} uv {:?}", t.width, t.height, &uv[..n]); }
            }
        }
    }
    println!("faces past their texture: {over}");
    for (i, t) in tex.textures().iter().enumerate().take(12) {
        std::fs::write(out.join(format!("t{i:03}_{}x{}.rgba", t.width, t.height)), &t.rgba)?;
    }
    Ok(())
}
