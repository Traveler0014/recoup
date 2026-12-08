//! 未压缩 24 位 BMP。休息缺省用包里的这一张，离线就能铺满屏幕。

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

pub fn bundled() -> Bmp {
    decode_bmp(include_bytes!("../assets/rest.bmp")).expect("包内休息图")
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
