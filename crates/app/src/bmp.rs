//! 休息图。24 位 BMP 仍走原来的解码；用户的文件还可以是 32 位 BMP、PNG 或 JPEG。

/// 再大的图不铺。避免把头里的宽高直接交给 StretchDIBits。
const MAX_DIM: i32 = 16_384;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bmp {
    pub width: i32,
    pub height: i32,
    /// 自下而上，每行按 4 字节对齐。
    pub stride: usize,
    pub bgr: Vec<u8>,
}

pub fn decode_bmp(data: &[u8]) -> Result<Bmp, String> {
    if data.len() < 54 || &data[0..2] != b"BM" {
        return Err("不是 BMP".into());
    }
    let offset = u32::from_le_bytes(data[10..14].try_into().unwrap()) as usize;
    let dib = u32::from_le_bytes(data[14..18].try_into().unwrap());
    if dib < 40 {
        return Err("BMP 信息头太短".into());
    }
    let width = i32::from_le_bytes(data[18..22].try_into().unwrap());
    let height_raw = i32::from_le_bytes(data[22..26].try_into().unwrap());
    let planes = u16::from_le_bytes(data[26..28].try_into().unwrap());
    let bpp = u16::from_le_bytes(data[28..30].try_into().unwrap());
    let compression = u32::from_le_bytes(data[30..34].try_into().unwrap());
    if width <= 0 || height_raw == 0 || planes != 1 || bpp != 24 || compression != 0 {
        return Err("只收未压缩的 24 位 BMP".into());
    }
    let bottom_up = height_raw > 0;
    let height_u = height_raw.unsigned_abs();
    if width > MAX_DIM || height_u > MAX_DIM as u32 {
        return Err("BMP 太大".into());
    }
    let height = height_u as usize;
    let stride = (width as usize)
        .checked_mul(3)
        .and_then(|n| n.checked_add(3))
        .map(|n| n & !3)
        .ok_or("BMP 太大")?;
    let need = stride.checked_mul(height).ok_or("BMP 太大")?;
    if offset.checked_add(need).is_none_or(|end| end > data.len()) {
        return Err("BMP 像素不够".into());
    }
    let slice = &data[offset..offset + need];
    let bgr = if bottom_up {
        slice.to_vec()
    } else {
        let mut flipped = vec![0u8; need];
        for y in 0..height {
            let src = y * stride;
            let dst = (height - 1 - y) * stride;
            flipped[dst..dst + stride].copy_from_slice(&slice[src..src + stride]);
        }
        flipped
    };
    Ok(Bmp {
        width,
        height: height as i32,
        stride,
        bgr,
    })
}

#[cfg(test)]
pub fn bundled() -> Bmp {
    decode_bmp(include_bytes!("../assets/rest.bmp")).expect("包内休息图")
}

/// 自上而下的 BGRA，一行 `width * 4` 字节。给 GDI 的结果图用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

pub fn decode_raster(data: &[u8]) -> Result<Raster, String> {
    if data.len() >= 2 && &data[..2] == b"BM" {
        return decode_bmp_raster(data);
    }
    decode_encoded(data)
}

fn decode_bmp_raster(data: &[u8]) -> Result<Raster, String> {
    if data.len() < 54 {
        return Err("不是 BMP".into());
    }
    let bpp = u16::from_le_bytes(data[28..30].try_into().unwrap());
    if bpp == 24 {
        return Ok(raster_from_bmp24(&decode_bmp(data)?));
    }
    if bpp != 32 {
        return Err("只收未压缩的 24 位或 32 位 BMP，或 PNG、JPEG".into());
    }
    let offset = u32::from_le_bytes(data[10..14].try_into().unwrap()) as usize;
    let dib = u32::from_le_bytes(data[14..18].try_into().unwrap());
    if dib < 40 {
        return Err("BMP 信息头太短".into());
    }
    let width = i32::from_le_bytes(data[18..22].try_into().unwrap());
    let height_raw = i32::from_le_bytes(data[22..26].try_into().unwrap());
    let planes = u16::from_le_bytes(data[26..28].try_into().unwrap());
    let compression = u32::from_le_bytes(data[30..34].try_into().unwrap());
    if width <= 0 || height_raw == 0 || planes != 1 || compression != 0 {
        return Err("只收未压缩的 24 位或 32 位 BMP，或 PNG、JPEG".into());
    }
    let bottom_up = height_raw > 0;
    let height_u = height_raw.unsigned_abs();
    if width > MAX_DIM || height_u > MAX_DIM as u32 {
        return Err("图片太大".into());
    }
    let height = height_u as usize;
    let stride = (width as usize)
        .checked_mul(4)
        .ok_or("图片太大")?;
    let need = stride.checked_mul(height).ok_or("图片太大")?;
    if offset.checked_add(need).is_none_or(|end| end > data.len()) {
        return Err("BMP 像素不够".into());
    }
    let slice = &data[offset..offset + need];
    let mut bgra = vec![0u8; need];
    for y in 0..height {
        let src_y = if bottom_up { height - 1 - y } else { y };
        let src = src_y * stride;
        let dst = y * stride;
        bgra[dst..dst + stride].copy_from_slice(&slice[src..src + stride]);
    }
    Ok(Raster {
        width,
        height: height as i32,
        bgra,
    })
}

fn raster_from_bmp24(bmp: &Bmp) -> Raster {
    let w = bmp.width as usize;
    let h = bmp.height as usize;
    let mut bgra = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_y = h - 1 - y;
        for x in 0..w {
            let s = src_y * bmp.stride + x * 3;
            let d = (y * w + x) * 4;
            bgra[d] = bmp.bgr[s];
            bgra[d + 1] = bmp.bgr[s + 1];
            bgra[d + 2] = bmp.bgr[s + 2];
            bgra[d + 3] = 255;
        }
    }
    Raster {
        width: bmp.width,
        height: bmp.height,
        bgra,
    }
}

fn decode_encoded(data: &[u8]) -> Result<Raster, String> {
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| format!("图片打不开：{e}"))?
        .into_dimensions()
        .map_err(|e| format!("图片打不开：{e}"))?;
    if w == 0 || h == 0 || w > MAX_DIM as u32 || h > MAX_DIM as u32 {
        return Err("图片太大".into());
    }
    let img = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| format!("图片打不开：{e}"))?
        .decode()
        .map_err(|e| format!("图片打不开：{e}"))?;
    let rgba = img.to_rgba8();
    let width = rgba.width() as usize;
    let mut bgra = vec![0u8; width * rgba.height() as usize * 4];
    for (i, px) in rgba.pixels().enumerate() {
        let d = i * 4;
        bgra[d] = px[2];
        bgra[d + 1] = px[1];
        bgra[d + 2] = px[0];
        bgra[d + 3] = px[3];
    }
    Ok(Raster {
        width: rgba.width() as i32,
        height: rgba.height() as i32,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_image_decodes() {
        let bmp = bundled();
        assert!(bmp.width > 0 && bmp.height > 0);
        assert_eq!(bmp.bgr.len(), bmp.stride * bmp.height as usize);
    }

    #[test]
    fn one_pixel_bottom_up() {
        let pixel = [10u8, 20, 30];
        let mut data = vec![0u8; 54 + 4];
        data[0] = b'B';
        data[1] = b'M';
        data[10..14].copy_from_slice(&54u32.to_le_bytes());
        data[14..18].copy_from_slice(&40u32.to_le_bytes());
        data[18..22].copy_from_slice(&1i32.to_le_bytes());
        data[22..26].copy_from_slice(&1i32.to_le_bytes());
        data[26..28].copy_from_slice(&1u16.to_le_bytes());
        data[28..30].copy_from_slice(&24u16.to_le_bytes());
        data[54..57].copy_from_slice(&pixel);
        let bmp = decode_bmp(&data).unwrap();
        assert_eq!(bmp.width, 1);
        assert_eq!(bmp.height, 1);
        assert_eq!(&bmp.bgr[..3], &pixel);
    }

    #[test]
    fn rejects_png() {
        assert!(decode_bmp(b"\x89PNG").is_err());
    }

    #[test]
    fn thirty_two_bit_bmp_comes_out_top_down() {
        let mut data = vec![0u8; 54 + 8];
        data[0] = b'B';
        data[1] = b'M';
        data[10..14].copy_from_slice(&54u32.to_le_bytes());
        data[14..18].copy_from_slice(&40u32.to_le_bytes());
        data[18..22].copy_from_slice(&1i32.to_le_bytes());
        data[22..26].copy_from_slice(&2i32.to_le_bytes());
        data[26..28].copy_from_slice(&1u16.to_le_bytes());
        data[28..30].copy_from_slice(&32u16.to_le_bytes());
        data[54..58].copy_from_slice(&[1, 2, 3, 4]);
        data[58..62].copy_from_slice(&[5, 6, 7, 8]);
        let raster = decode_raster(&data).unwrap();
        assert_eq!(raster.width, 1);
        assert_eq!(raster.height, 2);
        assert_eq!(&raster.bgra[0..4], &[5, 6, 7, 8]);
        assert_eq!(&raster.bgra[4..8], &[1, 2, 3, 4]);
    }

    #[test]
    fn png_decodes_and_a_huge_bmp_is_rejected_before_use() {
        let img = image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let raster = decode_raster(&bytes).unwrap();
        assert_eq!((raster.width, raster.height), (2, 1));
        assert_eq!(&raster.bgra[0..4], &[30, 20, 10, 255]);

        let mut huge = vec![0u8; 54];
        huge[0] = b'B';
        huge[1] = b'M';
        huge[10..14].copy_from_slice(&54u32.to_le_bytes());
        huge[14..18].copy_from_slice(&40u32.to_le_bytes());
        huge[18..22].copy_from_slice(&20_000i32.to_le_bytes());
        huge[22..26].copy_from_slice(&20_000i32.to_le_bytes());
        huge[26..28].copy_from_slice(&1u16.to_le_bytes());
        huge[28..30].copy_from_slice(&32u16.to_le_bytes());
        assert!(decode_raster(&huge).is_err());
    }

    #[test]
    fn huge_header_is_rejected() {
        let mut data = vec![0u8; 54];
        data[0] = b'B';
        data[1] = b'M';
        data[10..14].copy_from_slice(&54u32.to_le_bytes());
        data[14..18].copy_from_slice(&40u32.to_le_bytes());
        data[18..22].copy_from_slice(&i32::MAX.to_le_bytes());
        data[22..26].copy_from_slice(&i32::MAX.to_le_bytes());
        data[26..28].copy_from_slice(&1u16.to_le_bytes());
        data[28..30].copy_from_slice(&24u16.to_le_bytes());
        assert!(decode_bmp(&data).is_err());
    }
}
