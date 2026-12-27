//! Capture de l'écran et encodage. L'image ne quitte jamais la carte graphique.
use super::audio::Media;
use super::{mf, Shared, VideoInfo};
use crate::config::{Codec, Config};
use crate::nvenc::{self, bitstream, Params};
use crate::win::{self, now};
use std::sync::atomic::Ordering::Relaxed;
use windows::core::{w, Interface, Result as WResult};
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::*;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Attente précise sans accélérer l'horloge globale de Windows.
struct Timer(HANDLE);
impl Timer {
    fn new() -> WResult<Self> {
        unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .map(Self)
    }
    fn wait_until(&self, t: i64) {
        let d = t - now();
        if d > 0 {
            unsafe {
                if SetWaitableTimer(self.0, &-d, 0, None, None, false).is_ok() {
                    WaitForSingleObject(self.0, 1000);
                }
            }
        }
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Priorité donnée par Windows à ce fil ; à rendre, sinon une poignée se perd à chaque reprise.
struct Priority(HANDLE);
impl Priority {
    fn new() -> Option<Self> {
        unsafe { AvSetMmThreadCharacteristicsW(w!("Capture"), &mut 0) }.ok().map(Self)
    }
}
impl Drop for Priority {
    fn drop(&mut self) {
        let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
    }
}

fn texture(
    dev: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
    bind: D3D11_BIND_FLAG,
    init: Option<&[u8]>,
) -> WResult<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        ..Default::default()
    };
    let data = init.map(|d| D3D11_SUBRESOURCE_DATA {
        pSysMem: d.as_ptr().cast(),
        SysMemPitch: w * 4,
        SysMemSlicePitch: 0,
    });
    let mut t = None;
    unsafe { dev.CreateTexture2D(&desc, data.as_ref().map(|d| d as *const _), Some(&mut t))? };
    Ok(t.unwrap())
}

/// Forme du curseur : une couche normale et une couche d'inversion (curseur texte).
struct Shape {
    size: (u32, u32),
    normal: Option<ID3D11ShaderResourceView>,
    invert: Option<ID3D11ShaderResourceView>,
}

/// Convertit la forme reçue de Windows en deux images BGRA (normale, inversion).
fn decode_shape(i: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, d: &[u8]) -> (u32, u32, Vec<u8>, Vec<u8>) {
    let mono = i.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
    let masked = i.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
    let (w, h) = (i.Width, if mono { i.Height / 2 } else { i.Height });
    let n = (w * h * 4) as usize;
    let (mut normal, mut invert) = (vec![0u8; n], vec![0u8; n]);
    for y in 0..h {
        for x in 0..w {
            let o = ((y * w + x) * 4) as usize;
            if mono {
                let bit = |row: u32| {
                    d.get((row * i.Pitch + x / 8) as usize).is_some_and(|b| b >> (7 - x % 8) & 1 == 1)
                };
                match (bit(y), bit(y + h)) {
                    (false, xor) => normal[o..o + 4].copy_from_slice(&if xor { [255; 4] } else { [0, 0, 0, 255] }),
                    (true, true) => invert[o..o + 4].fill(255),
                    (true, false) => {}
                }
            } else {
                let s = (y * i.Pitch + x * 4) as usize;
                let Some(&[b, g, r, a]) = d.get(s..s + 4) else { continue };
                if !masked {
                    normal[o..o + 4].copy_from_slice(&[b, g, r, a]);
                } else if a == 0 {
                    normal[o..o + 4].copy_from_slice(&[b, g, r, 255]);
                } else {
                    invert[o..o + 4].copy_from_slice(&[b, g, r, 255]);
                }
            }
        }
    }
    (w, h, normal, invert)
}

/// Tourne une image vers la gauche de `rot` quarts de tour. Windows livre l'image d'un écran
/// pivoté telle que la dalle l'affiche, mais le curseur droit : il faut le coucher aussi.
fn turned(w: u32, h: u32, px: &[u8], rot: u32) -> (u32, u32, Vec<u8>) {
    let (tw, th) = if rot % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(px.len());
    for v in 0..th {
        for u in 0..tw {
            let (x, y) = match rot {
                1 => (w - 1 - v, u),
                2 => (w - 1 - u, h - 1 - v),
                3 => (v, h - 1 - u),
                _ => (u, v),
            };
            let o = ((y * w + x) * 4) as usize;
            out.extend_from_slice(&px[o..o + 4]);
        }
    }
    (tw, th, out)
}

/// Place d'un curseur déjà tourné sur l'image couchée, d'après sa position sur le bureau.
fn turned_pos(desk: (u32, u32), size: (u32, u32), pos: (i32, i32), rot: u32) -> (i32, i32) {
    let (right, bottom) = (desk.0 as i32 - size.0 as i32, desk.1 as i32 - size.1 as i32);
    match rot {
        1 => (pos.1, bottom - pos.0),
        2 => (right - pos.0, bottom - pos.1),
        3 => (right - pos.1, pos.0),
        _ => pos,
    }
}

struct CursorPainter {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    alpha: ID3D11BlendState,
    invert: ID3D11BlendState,
}

impl CursorPainter {
    fn new(dev: &ID3D11Device) -> WResult<Self> {
        let blend = |src, dst| -> WResult<ID3D11BlendState> {
            let mut d = D3D11_BLEND_DESC::default();
            d.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: src,
                DestBlend: dst,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ZERO,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: 15,
            };
            let mut b = None;
            unsafe { dev.CreateBlendState(&d, Some(&mut b))? };
            Ok(b.unwrap())
        };
        unsafe {
            let (mut vs, mut ps, mut cb, mut sampler) = (None, None, None, None);
            dev.CreateVertexShader(include_bytes!("cursor_vs.cso"), None, Some(&mut vs))?;
            dev.CreatePixelShader(include_bytes!("cursor_ps.cso"), None, Some(&mut ps))?;
            dev.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: 16,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )?;
            dev.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_POINT,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            Ok(Self {
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                cb: cb.unwrap(),
                sampler: sampler.unwrap(),
                alpha: blend(D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA)?,
                invert: blend(D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_COLOR)?,
            })
        }
    }

    fn draw(&self, c: &ID3D11DeviceContext, desk: &Desk, shape: &Shape, pos: (i32, i32)) {
        let (w, h) = (desk.w as f32, desk.h as f32);
        let x = |v: f32| v / w * 2.0 - 1.0;
        let y = |v: f32| 1.0 - v / h * 2.0;
        let rect = [
            x(pos.0 as f32),
            y(pos.1 as f32),
            x((pos.0 + shape.size.0 as i32) as f32),
            y((pos.1 + shape.size.1 as i32) as f32),
        ];
        unsafe {
            c.UpdateSubresource(&self.cb, 0, None, rect.as_ptr().cast(), 0, 0);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w, Height: h, MaxDepth: 1.0, ..Default::default() }]));
            c.OMSetRenderTargets(Some(&[Some(desk.target.clone())]), None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            c.VSSetShader(&self.vs, None);
            c.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            c.PSSetShader(&self.ps, None);
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            for (layer, blend) in [(&shape.normal, &self.alpha), (&shape.invert, &self.invert)] {
                if let Some(v) = layer {
                    c.OMSetBlendState(blend, None, u32::MAX);
                    c.PSSetShaderResources(0, Some(&[Some(v.clone())]));
                    c.Draw(4, 0);
                }
            }
            c.OMSetRenderTargets(None, None);
        }
    }
}

/// Partie visible du curseur, en pixels de l'écran. Rien s'il est entièrement dehors.
fn visible_part(screen: (u32, u32), size: (u32, u32), pos: (i32, i32)) -> Option<D3D11_BOX> {
    let clip = |p: i32, len: u32, max: u32| {
        let end = (p as i64 + len as i64).clamp(0, max as i64) as u32;
        ((p.max(0) as u32).min(end), end)
    };
    let (left, right) = clip(pos.0, size.0, screen.0);
    let (top, bottom) = clip(pos.1, size.1, screen.1);
    (left < right && top < bottom).then_some(D3D11_BOX { left, top, front: 0, right, bottom, back: 1 })
}

/// Dernière image du bureau. Le curseur est dessiné dessus ; les pixels qu'il cache sont
/// gardés à part, ce qui évite de copier tout l'écran à chaque image.
struct Desk {
    w: u32,
    h: u32,
    tex: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    /// Pixels cachés, et taille de cette texture.
    under: Option<(ID3D11Texture2D, u32, u32)>,
    /// Zone recouverte par le curseur en ce moment.
    covered: Option<D3D11_BOX>,
}

impl Desk {
    fn new(dev: &ID3D11Device, w: u32, h: u32) -> WResult<Self> {
        let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        let tex = texture(dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, bind, None)?;
        let mut target = None;
        unsafe { dev.CreateRenderTargetView(&tex, None, Some(&mut target))? };
        Ok(Self { w, h, tex, target: target.unwrap(), under: None, covered: None })
    }

    fn update(&mut self, c: &ID3D11DeviceContext, image: &ID3D11Texture2D) {
        unsafe { c.CopyResource(&self.tex, image) };
        self.covered = None;
    }

    /// Place le curseur, après avoir effacé le précédent.
    fn set_cursor(
        &mut self,
        dev: &ID3D11Device,
        c: &ID3D11DeviceContext,
        painter: &CursorPainter,
        cursor: Option<(&Shape, (i32, i32))>,
    ) -> WResult<()> {
        if let (Some(b), Some((under, ..))) = (self.covered.take(), &self.under) {
            let from = D3D11_BOX { left: 0, top: 0, front: 0, right: b.right - b.left, bottom: b.bottom - b.top, back: 1 };
            unsafe { c.CopySubresourceRegion(&self.tex, 0, b.left, b.top, 0, under, 0, Some(&from)) };
        }
        let Some((shape, pos)) = cursor else { return Ok(()) };
        let Some(b) = visible_part((self.w, self.h), shape.size, pos) else { return Ok(()) };
        let (w, h) = shape.size;
        if self.under.as_ref().is_none_or(|u| u.1 < w || u.2 < h) {
            let (w, h) = self.under.as_ref().map_or((w, h), |u| (u.1.max(w), u.2.max(h)));
            let t = texture(dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, None)?;
            self.under = Some((t, w, h));
        }
        if let Some((under, ..)) = &self.under {
            unsafe { c.CopySubresourceRegion(under, 0, 0, 0, 0, &self.tex, 0, Some(&b)) };
            painter.draw(c, self, shape, pos);
            self.covered = Some(b);
        }
        Ok(())
    }
}

/// Tout ce qui dépend de la taille de l'écran source.
/// Conversion du bureau en NV12 par deux dessins. Même résultat que le processeur vidéo de
/// Windows, à l'arrondi près, pour un coût bien moindre en jeu.
struct Converter {
    vs: ID3D11VertexShader,
    ps: [ID3D11PixelShader; 2],
    sampler: ID3D11SamplerState,
    image: ID3D11ShaderResourceView,
    /// Luminosité et couleur de chaque surface à encoder.
    outs: Vec<[ID3D11RenderTargetView; 2]>,
}

impl Converter {
    fn new(dev: &ID3D11Device, desk: &Desk, nv12: &[ID3D11Texture2D]) -> WResult<Self> {
        let pixel = |code: &[u8]| -> WResult<ID3D11PixelShader> {
            let mut p = None;
            unsafe { dev.CreatePixelShader(code, None, Some(&mut p))? };
            Ok(p.unwrap())
        };
        let plane = |t: &ID3D11Texture2D, format| -> WResult<ID3D11RenderTargetView> {
            let d = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: format,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut v = None;
            unsafe { dev.CreateRenderTargetView(t, Some(&d), Some(&mut v))? };
            Ok(v.unwrap())
        };
        let outs = nv12
            .iter()
            .map(|t| Ok([plane(t, DXGI_FORMAT_R8_UNORM)?, plane(t, DXGI_FORMAT_R8G8_UNORM)?]))
            .collect::<WResult<_>>()?;
        let ps = [pixel(include_bytes!("convert_y.cso"))?, pixel(include_bytes!("convert_uv.cso"))?];
        let (mut vs, mut sampler, mut image) = (None, None, None);
        unsafe {
            dev.CreateVertexShader(include_bytes!("convert_vs.cso"), None, Some(&mut vs))?;
            dev.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            dev.CreateShaderResourceView(&desk.tex, None, Some(&mut image))?;
        }
        Ok(Self { vs: vs.unwrap(), ps, sampler: sampler.unwrap(), image: image.unwrap(), outs })
    }

    fn draw(&self, c: &ID3D11DeviceContext, desk: &Desk, out: usize) {
        unsafe {
            c.OMSetBlendState(None, None, u32::MAX);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            for (i, target) in self.outs[out].iter().enumerate() {
                // La cible d'abord : le curseur vient peut-être d'être dessiné sur l'image lue.
                c.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
                c.PSSetShaderResources(0, Some(&[Some(self.image.clone())]));
                let (w, h) = ((desk.w >> i) as f32, (desk.h >> i) as f32);
                c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w, Height: h, MaxDepth: 1.0, ..Default::default() }]));
                c.PSSetShader(&self.ps[i], None);
                c.Draw(3, 0);
            }
            c.OMSetRenderTargets(None, None);
            c.PSSetShaderResources(0, Some(&[None]));
        }
    }
}

struct Source {
    desk: Desk,
    /// Quarts de tour de l'écran, vers la droite.
    rot: u32,
    vp: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
    outs: Vec<ID3D11VideoProcessorOutputView>,
    /// Absent si l'image doit être réduite ou tournée : le processeur vidéo s'en charge.
    converter: Option<Converter>,
}

const NVIDIA: u32 = 0x10DE;

struct Gpu {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext1,
    nvidia: bool,
}

impl Gpu {
    fn new(adapter: &IDXGIAdapter1) -> WResult<Self> {
        let (mut dev, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                // Sans fils internes au pilote : nos quelques appels par image coûtent moins
                // cher faits sur place que transmis à un autre fil.
                D3D11_CREATE_DEVICE_BGRA_SUPPORT
                    | D3D11_CREATE_DEVICE_VIDEO_SUPPORT
                    | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )?;
            let (dev, ctx): (ID3D11Device, ID3D11DeviceContext) = (dev.unwrap(), ctx.unwrap());
            let _ = ctx.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            // Nos copies, minuscules, passent avant le rendu du jeu : pas d'images perdues
            // quand la carte est saturée.
            let _ = dev.cast::<IDXGIDevice>()?.SetGPUThreadPriority(7);
            let nvidia = adapter.GetDesc1()?.VendorId == NVIDIA;
            Ok(Self { vdev: dev.cast()?, vctx: ctx.cast()?, dev, ctx, nvidia })
        }
    }

    fn source(&self, w: u32, h: u32, rot: u32, out: (u32, u32), nv12: &[ID3D11Texture2D]) -> WResult<Source> {
        let desk = Desk::new(&self.dev, w, h)?;
        unsafe {
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL { Numerator: 60, Denominator: 1 },
                InputWidth: w,
                InputHeight: h,
                OutputFrameRate: DXGI_RATIONAL { Numerator: 60, Denominator: 1 },
                OutputWidth: out.0,
                OutputHeight: out.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
            };
            let en = self.vdev.CreateVideoProcessorEnumerator(&content)?;
            let vp = self.vdev.CreateVideoProcessor(&en, 0)?;
            let d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut input = None;
            self.vdev.CreateVideoProcessorInputView(&desk.tex, &en, &d, Some(&mut input))?;
            let mut outs = Vec::new();
            for t in nv12 {
                let d = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                let mut v = None;
                self.vdev.CreateVideoProcessorOutputView(t, &en, &d, Some(&mut v))?;
                outs.push(v.unwrap());
            }
            // Pas d'« amélioration » du pilote : l'image est restituée telle quelle.
            self.vctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            self.vctx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            self.vctx.VideoProcessorSetStreamColorSpace1(&vp, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            self.vctx.VideoProcessorSetOutputColorSpace1(&vp, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            if rot != 0 {
                self.vctx.VideoProcessorSetStreamRotation(&vp, 0, true, D3D11_VIDEO_PROCESSOR_ROTATION(rot as i32));
            }
            // Proportions conservées si le jeu change la définition de l'écran.
            let (w, h) = if rot % 2 == 1 { (h, w) } else { (w, h) };
            let k = (out.0 as f64 / w as f64).min(out.1 as f64 / h as f64);
            let (dw, dh) = (
                ((w as f64 * k).round() as i32).min(out.0 as i32),
                ((h as f64 * k).round() as i32).min(out.1 as i32),
            );
            let (dx, dy) = ((out.0 as i32 - dw) / 2, (out.1 as i32 - dh) / 2);
            let dst = RECT { left: dx, top: dy, right: dx + dw, bottom: dy + dh };
            self.vctx.VideoProcessorSetStreamDestRect(&vp, 0, true, Some(&dst));
            let converter = (self.nvidia && rot == 0 && out == (desk.w, desk.h))
                .then(|| Converter::new(&self.dev, &desk, nv12).ok())
                .flatten();
            Ok(Source { desk, rot, vp, input: input.unwrap(), outs, converter })
        }
    }

    fn convert(&self, s: &Source, out: usize) -> WResult<()> {
        if let Some(c) = &s.converter {
            c.draw(&self.ctx, &s.desk, out);
            return Ok(());
        }
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(s.input.clone())),
            ..Default::default()
        };
        let mut streams = [stream];
        let r = unsafe { self.vctx.VideoProcessorBlt(&s.vp, &s.outs[out], 0, &streams) };
        unsafe { std::mem::ManuallyDrop::drop(&mut streams[0].pInputSurface) };
        r
    }

    fn view(&self, w: u32, h: u32, px: &[u8]) -> WResult<Option<ID3D11ShaderResourceView>> {
        if px.chunks_exact(4).all(|p| p[3] == 0) {
            return Ok(None);
        }
        let t = texture(&self.dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, Some(px))?;
        let mut v = None;
        unsafe { self.dev.CreateShaderResourceView(&t, None, Some(&mut v))? };
        Ok(v)
    }
}

/// Écran à enregistrer : celui choisi, sinon le principal, sinon le premier.
fn wanted<'a>(cfg: &Config, all: &'a [win::Monitor]) -> Option<&'a win::Monitor> {
    all.iter().find(|m| m.name == cfg.monitor).or_else(|| all.iter().find(|m| m.primary)).or(all.first())
}

/// Suit les écrans éteints, débranchés ou revenus.
struct Screens {
    factory: IDXGIFactory1,
    check_at: i64,
    /// Depuis quand un autre écran devrait être enregistré.
    moved: Option<i64>,
}

impl Screens {
    fn new() -> WResult<Self> {
        Ok(Self { factory: unsafe { CreateDXGIFactory1()? }, check_at: 0, moved: None })
    }

    /// Un écran rallumé demande une nouvelle sortie : l'ancienne ne rend plus d'images.
    fn follow(&mut self, cfg: &Config, name: &str, output: &mut IDXGIOutput1) -> Result<(), Error> {
        let t = now();
        if t < self.check_at {
            return Ok(());
        }
        self.check_at = t + 20_000_000;
        if self.moved.is_none() && unsafe { self.factory.IsCurrent() }.as_bool() {
            return Ok(());
        }
        // Pendant un changement, Windows peut refuser de répondre : on redemandera.
        let (Ok(factory), Ok(all)) = (unsafe { CreateDXGIFactory1() }, win::monitors()) else { return Ok(()) };
        self.factory = factory;
        match wanted(cfg, &all) {
            Some(m) if m.name == name => {
                *output = m.output.clone();
                self.moved = None;
            }
            // Un écran qui clignote en s'allumant ne doit pas vider la mémoire.
            Some(_) if t - *self.moved.get_or_insert(t) > 100_000_000 => return Err("changement d'écran".into()),
            _ => {}
        }
        Ok(())
    }
}

/// Définition du bureau changée pour de bon : les clips doivent prendre la nouvelle. Celle
/// qu'un jeu impose le temps d'une partie ne compte pas, Windows ne l'inscrit pas.
struct Resized {
    from: Option<(u32, u32)>,
    check_at: i64,
    since: Option<i64>,
}

impl Resized {
    /// Vrai quand la taille des clips `differs` depuis 10 s ; Windows laisse 15 s pour annuler.
    fn due(&mut self, t: i64, size: impl FnOnce() -> Option<(u32, u32)>, differs: impl FnOnce((u32, u32)) -> bool) -> bool {
        if t < self.check_at {
            return false;
        }
        self.check_at = t + 20_000_000;
        match size() {
            Some(s) if self.from.is_some_and(|f| f != s) && differs(s) => t - *self.since.get_or_insert(t) >= 100_000_000,
            _ => {
                self.since = None;
                false
            }
        }
    }
}

/// Définition du bureau, tant que l'écran l'affiche : un jeu peut en imposer une autre.
fn settled(lasting: Option<(u32, u32)>, shown: Option<(u32, u32)>) -> Option<(u32, u32)> {
    lasting.filter(|l| shown.is_none_or(|s| s == *l))
}

struct Grabber {
    output: IDXGIOutput1,
    dup: Option<IDXGIOutputDuplication>,
    retry_at: i64,
    /// Quarts de tour de l'écran, vers la droite.
    rot: u32,
    /// Depuis quand la capture est ouverte, et depuis quand Windows la refuse.
    opened: i64,
    lost: Option<i64>,
    /// Prend aussi une image que Windows dit vide.
    any: bool,
    show_cursor: bool,
    pos: (i32, i32),
    visible: bool,
    shape: Option<Shape>,
    shape_buf: Vec<u8>,
}

impl Grabber {
    /// Récupère la dernière image. Vrai si l'image finale a changé.
    fn grab(&mut self, gpu: &Gpu, src: &mut Option<Source>, out: (u32, u32), nv12: &[ID3D11Texture2D]) -> Result<bool, Error> {
        if self.dup.is_none() {
            // Écran verrouillé, UAC ou changement de mode : la capture reviendra.
            if now() < self.retry_at {
                return Ok(false);
            }
            match unsafe { self.output.DuplicateOutput(&gpu.dev) } {
                Ok(d) => {
                    let rot = (unsafe { d.GetDesc() }.Rotation.0 - 1).clamp(0, 3) as u32;
                    if rot != self.rot {
                        (self.rot, self.shape) = (rot, None);
                    }
                    (self.opened, self.lost) = (now(), None);
                    self.dup = Some(d);
                }
                Err(e) => {
                    unsafe { gpu.dev.GetDeviceRemovedReason() }?;
                    let t = now();
                    self.retry_at = t + 2_500_000;
                    if e.code() == E_ACCESSDENIED || e.code() == DXGI_ERROR_SESSION_DISCONNECTED {
                        self.lost = None;
                        return Ok(false);
                    }
                    // Un changement de mode provoque des refus passagers : repartir tout de
                    // suite viderait la mémoire et couperait l'enregistrement en deux.
                    let refused = e.code() == DXGI_ERROR_UNSUPPORTED || e.code() == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE;
                    if refused && src.is_none() || t - *self.lost.get_or_insert(t) > 100_000_000 {
                        return Err(format!("capture de l'écran refusée : {e}").into());
                    }
                    return Ok(false);
                }
            }
        }
        let dup = self.dup.clone().unwrap();
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res = None;
        if let Err(e) = unsafe { dup.AcquireNextFrame(0, &mut info, &mut res) } {
            if e.code() != DXGI_ERROR_WAIT_TIMEOUT {
                unsafe { gpu.dev.GetDeviceRemovedReason() }?;
                self.dup = None;
                self.retry_at = 0;
            } else if src.is_none() && !self.any && now() - self.opened > 10_000_000 {
                // Écran parfaitement immobile : on reprend du début, sans être difficile.
                (self.dup, self.any) = (None, true);
            }
            return Ok(false);
        }
        let r = self.take(gpu, &dup, &info, res, src, out, nv12);
        let _ = unsafe { dup.ReleaseFrame() };
        r
    }

    #[allow(clippy::too_many_arguments)]
    fn take(
        &mut self,
        gpu: &Gpu,
        dup: &IDXGIOutputDuplication,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        res: Option<IDXGIResource>,
        src: &mut Option<Source>,
        out: (u32, u32),
        nv12: &[ID3D11Texture2D],
    ) -> Result<bool, Error> {
        let mut changed = false;
        // Sans heure de présentation, l'image est vide : presque toujours la première.
        if let (true, Some(res)) = (info.LastPresentTime != 0 || src.is_none() && self.any, res) {
            let tex: ID3D11Texture2D = res.cast()?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { tex.GetDesc(&mut d) };
            if src.as_ref().is_none_or(|s| (s.desk.w, s.desk.h, s.rot) != (d.Width, d.Height, self.rot)) {
                *src = Some(gpu.source(d.Width, d.Height, self.rot, out, nv12)?);
            }
            src.as_mut().unwrap().desk.update(&gpu.ctx, &tex);
            changed = true;
        }
        if self.show_cursor && info.LastMouseUpdateTime != 0 {
            let was = self.visible;
            self.visible = info.PointerPosition.Visible.as_bool();
            if self.visible {
                let p = info.PointerPosition.Position;
                changed |= !was || self.pos != (p.x, p.y);
                self.pos = (p.x, p.y);
            }
            changed |= was != self.visible;
        }
        if self.show_cursor && info.PointerShapeBufferSize > 0 {
            self.shape_buf.resize(info.PointerShapeBufferSize as usize, 0);
            let mut need = 0;
            let mut si = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
            let r = unsafe {
                dup.GetFramePointerShape(
                    self.shape_buf.len() as u32,
                    self.shape_buf.as_mut_ptr().cast(),
                    &mut need,
                    &mut si,
                )
            };
            if r.is_err() {
                // Le bureau vient de changer : la capture se rouvre, sans rien perdre d'autre.
                unsafe { gpu.dev.GetDeviceRemovedReason() }?;
                self.dup = None;
                return Ok(changed);
            }
            let (w, h, normal, invert) = decode_shape(&si, &self.shape_buf);
            let (tw, th, normal) = turned(w, h, &normal, self.rot);
            let (.., invert) = turned(w, h, &invert, self.rot);
            self.shape = Some(Shape {
                size: (tw, th),
                normal: gpu.view(tw, th, &normal)?,
                invert: gpu.view(tw, th, &invert)?,
            });
            changed |= self.visible;
        }
        Ok(changed)
    }
}

/// L'encodeur de la carte qui affiche l'écran : l'image n'en change jamais.
enum Encoder {
    Nvidia(nvenc::Encoder),
    /// AMD, Intel et les autres. Media Foundation se ferme après l'encodeur.
    Windows(mf::Encoder, #[allow(dead_code)] Media),
}

impl Encoder {
    fn new(dev: &ID3D11Device, adapter: &IDXGIAdapter1, p: &Params) -> Result<Self, Error> {
        let nvidia = unsafe { adapter.GetDesc1()? }.VendorId == NVIDIA;
        // Développement seulement : le pilote NVIDIA offre aussi un encodeur à Media Foundation.
        #[cfg(debug_assertions)]
        let nvidia = nvidia && std::env::var_os("REC_MF").is_none();
        if nvidia {
            return Ok(Self::Nvidia(nvenc::Encoder::new(dev, p)?));
        }
        let media = Media::new()?;
        Ok(Self::Windows(mf::Encoder::new(dev, p)?, media))
    }

    /// Crée les surfaces à encoder ; leur numéro est leur rang.
    fn surfaces(&mut self, dev: &ID3D11Device, (w, h): (u32, u32)) -> Result<Vec<ID3D11Texture2D>, Error> {
        let target = D3D11_BIND_RENDER_TARGET;
        let make = |bind| texture(dev, w, h, DXGI_FORMAT_NV12, bind, None);
        let mut all = Vec::new();
        match self {
            Self::Nvidia(e) => {
                for _ in 0..nvenc::SURFACES {
                    let t = make(target)?;
                    e.register(&t)?;
                    all.push(t);
                }
            }
            Self::Windows(e, _) => {
                for _ in 0..mf::SURFACES {
                    // Certains pilotes exigent la seconde mention, d'autres la refusent.
                    let t = make(target | D3D11_BIND_VIDEO_ENCODER).or_else(|_| make(target))?;
                    e.register(&t);
                    all.push(t);
                }
            }
        }
        Ok(all)
    }

    fn free_surface(&self) -> Option<usize> {
        match self {
            Self::Nvidia(e) => e.free_surface(),
            Self::Windows(e, _) => e.free_surface(),
        }
    }

    /// Encode une surface et range dans la mémoire les images terminées.
    fn encode(&mut self, surface: usize, frame: i64, codec: Codec, out: (u32, u32), sh: &Shared) -> Result<(), Error> {
        let push = |f, key, slices, data: &[u8]| {
            // En très grand, le HEVC peut arriver en plusieurs tranches sans que ce soit annoncé.
            let slices = if codec == Codec::Hevc { u32::MAX } else { slices };
            bitstream::packet(codec, data, slices, |parts| sh.video.lock().unwrap().push(f, key, parts))
        };
        match self {
            Self::Nvidia(e) => {
                e.submit(surface, frame)?;
                e.drain(push)?;
            }
            Self::Windows(e, _) => {
                e.encode(surface, frame, |config, f, key, data| {
                    sh.video_info.get_or_init(|| VideoInfo { width: out.0, height: out.1, codec: config.clone() });
                    // Le nombre de tranches n'est pas annoncé : on les cherche toutes.
                    push(f, key, u32::MAX, data)
                })?;
            }
        }
        Ok(())
    }
}

/// Définition de sortie : jamais agrandie, toujours paire. En H.264, les cartes graphiques
/// s'arrêtent à 4096 pixels : un écran plus large est réduit, au lieu de ne rien enregistrer.
pub fn output_size(w: u32, h: u32, wanted: u32, codec: Codec) -> (u32, u32) {
    let out = scaled(w, h, wanted);
    let long = out.0.max(out.1);
    if codec == Codec::H264 && long > 4096 {
        let (w, h) = scaled(w, h, (out.1 as u64 * 4096 / long as u64) as u32);
        return (w.min(4096), h.min(4096));
    }
    out
}

fn scaled(w: u32, h: u32, wanted: u32) -> (u32, u32) {
    if wanted == 0 || wanted >= h {
        return (w & !1, h & !1);
    }
    let ow = (w as u64 * wanted as u64 + h as u64 / 2) / h as u64;
    (((ow + 1) as u32) & !1, wanted & !1)
}

pub fn run(cfg: &Config, sh: &Shared) -> Result<(), Error> {
    let mut screens = Screens::new()?;
    let mons = win::monitors()?;
    let mon = wanted(cfg, &mons).ok_or("aucun écran détecté")?;
    let gpu = Gpu::new(&mon.adapter)?;
    // Un jeu a pu changer la définition juste avant : celle du bureau compte, si elle est plus
    // grande, sinon tous les clips suivants resteraient petits.
    let lasting = win::lasting_size(&mon.name);
    let (w, h) = lasting
        .filter(|(w, h)| (*w > mon.width || *h > mon.height) && (w > h) == (mon.width > mon.height))
        .unwrap_or((mon.width, mon.height));
    let out = output_size(w, h, cfg.height, cfg.codec);
    let mut resized = Resized { from: Some((w, h)), check_at: 0, since: None };
    let mut enc = Encoder::new(
        &gpu.dev,
        &mon.adapter,
        &Params { width: out.0, height: out.1, fps: cfg.fps, codec: cfg.codec, bitrate_mbps: cfg.bitrate_mbps },
    )?;
    let nv12 = enc.surfaces(&gpu.dev, out)?;
    if let Encoder::Nvidia(e) = &enc {
        let _ = sh.video_info.set(VideoInfo { width: out.0, height: out.1, codec: e.codec_config()? });
    }
    let painter = CursorPainter::new(&gpu.dev)?;
    let mut grabber = Grabber {
        output: mon.output.clone(),
        dup: None,
        retry_at: 0,
        rot: 0,
        opened: 0,
        lost: None,
        any: false,
        show_cursor: cfg.cursor,
        pos: (0, 0),
        visible: false,
        shape: None,
        shape_buf: Vec::new(),
    };
    let _priority = Priority::new();
    let timer = Timer::new()?;
    let fps = cfg.fps as i64;
    let index = |t: i64| (t - sh.t0) * fps / 10_000_000;
    let mut src = None;
    let mut current = None;
    // Image reçue mais pas encore convertie, faute de surface libre.
    let mut dirty = true;
    let mut frame = index(now()) + 1;
    while !sh.stop.load(Relaxed) {
        timer.wait_until(sh.t0 + (frame * 10_000_000 + fps - 1) / fps);
        let late = index(now()) - frame;
        if late > fps * 5 {
            return Err("reprise après une mise en veille ou un blocage".into());
        }
        // En retard, on saute des images plutôt que de décaler le son.
        frame += late.max(0);
        screens.follow(cfg, &mon.name, &mut grabber.output)?;
        let size = |(w, h)| output_size(w, h, cfg.height, cfg.codec);
        let shown = src.as_ref().map(|s: &Source| if s.rot % 2 == 1 { (s.desk.h, s.desk.w) } else { (s.desk.w, s.desk.h) });
        if resized.due(now(), || settled(win::lasting_size(&mon.name), shown), |s| size(s) != out) {
            return Err("changement de définition".into());
        }
        dirty |= grabber.grab(&gpu, &mut src, out, &nv12)?;
        if dirty {
            if let (Some(s), Some(free)) = (&mut src, enc.free_surface()) {
                let size = (s.desk.w, s.desk.h);
                let cursor = grabber
                    .shape
                    .as_ref()
                    .filter(|_| grabber.visible)
                    .map(|c| (c, turned_pos(size, c.size, grabber.pos, s.rot)));
                s.desk.set_cursor(&gpu.dev, &gpu.ctx, &painter, cursor)?;
                gpu.convert(s, free)?;
                current = Some(free);
                dirty = false;
            }
        }
        if let Some(c) = current {
            enc.encode(c, frame, cfg.codec, out, sh)?;
            if let Some(e) = sh.video.lock().unwrap().error() {
                return Err(format!("le disque du tampon ne répond plus ({e})").into());
            }
            sh.recording.store(true, Relaxed);
        }
        frame += 1;
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailles_de_sortie() {
        let size = |w, h, wanted| output_size(w, h, wanted, Codec::H264);
        assert_eq!(size(1920, 1080, 0), (1920, 1080));
        assert_eq!(size(1920, 1080, 720), (1280, 720));
        assert_eq!(size(1920, 1080, 1440), (1920, 1080));
        assert_eq!(size(3440, 1440, 1080), (2580, 1080));
        assert_eq!(size(1366, 768, 0), (1366, 768));
        assert_eq!(size(3840, 2160, 0), (3840, 2160));
        // Plus large que ce que le H.264 accepte.
        assert_eq!(size(5120, 1440, 0), (4096, 1152));
        assert_eq!(size(2880, 5120, 0), (2304, 4096));
        assert_eq!(output_size(5120, 1440, 0, Codec::Hevc), (5120, 1440));
        for w in 4097..5200 {
            let (a, b) = size(w, 1440, 0);
            assert!(a <= 4096 && b <= 4096 && a % 2 == 0 && b % 2 == 0, "{w} : {a} x {b}");
        }
    }

    #[test]
    fn definition_changee_pour_de_bon() {
        let s = 10_000_000;
        let new = || Resized { from: Some((1920, 1080)), check_at: 0, since: None };
        let due = |r: &mut Resized, t: i64, size| r.due(t * s, || Some(size), |x| x != (1920, 1080));
        let mut r = new();
        assert!((0..60).all(|t| !due(&mut r, t, (1920, 1080))));
        assert!((60..70).all(|t| !due(&mut r, t, (2560, 1440))));
        assert!((70..74).any(|t| due(&mut r, t, (2560, 1440))));
        // Revenue avant 10 s : rien ne redémarre, et le compte repart de zéro.
        let mut r = new();
        assert!((0..8).all(|t| !due(&mut r, t, (2560, 1440))));
        assert!((8..12).all(|t| !due(&mut r, t, (1920, 1080))));
        assert!((12..20).all(|t| !due(&mut r, t, (2560, 1440))));
        // Capture démarrée pendant un jeu en 4K, sur un bureau en 1080p : rien ne bouge pendant
        // la partie, les clips suivent le bureau une fois le jeu fermé.
        let mut r = Resized { from: Some((3840, 2160)), check_at: 0, since: None };
        let mut due = |t: i64, shown| r.due(t * s, || settled(Some((1920, 1080)), Some(shown)), |x| x != (3840, 2160));
        assert!((0..600).all(|t| !due(t, (3840, 2160))));
        assert!((600..610).all(|t| !due(t, (1920, 1080))));
        assert!((610..614).any(|t| due(t, (1920, 1080))));
        // Clips limités en hauteur : leur taille ne change pas, inutile de redémarrer.
        let mut r = new();
        assert!((0..60).all(|t| !r.due(t * s, || Some((3840, 2160)), |_| false)));
    }

    /// Chaque point du curseur, couché puis redressé avec l'écran, retombe où il était.
    #[test]
    fn curseur_sur_un_ecran_pivote() {
        let (w, h) = (3u32, 5u32);
        let px: Vec<u8> = (0..w * h).flat_map(|i| [i as u8, 0, 0, 255]).collect();
        let desk = (40u32, 24u32);
        for rot in 0..4 {
            let (tw, th, t) = turned(w, h, &px, rot);
            for pos in [(7, 9), (-2, 1), (20, 20)] {
                let at = turned_pos(desk, (tw, th), pos, rot);
                for (n, p) in t.chunks_exact(4).enumerate() {
                    let (x, y) = (at.0 + n as i32 % tw as i32, at.1 + n as i32 / tw as i32);
                    // De la dalle au bureau, comme le décrit Microsoft pour les zones modifiées.
                    let (dx, dy) = match rot {
                        1 => (desk.1 as i32 - 1 - y, x),
                        2 => (desk.0 as i32 - 1 - x, desk.1 as i32 - 1 - y),
                        3 => (y, desk.0 as i32 - 1 - x),
                        _ => (x, y),
                    };
                    let i = p[0] as i32;
                    assert_eq!((dx, dy), (pos.0 + i % w as i32, pos.1 + i / w as i32), "rotation {rot}");
                }
            }
        }
    }

    /// `cargo test pivote -- --ignored` : l'image tournée par la carte graphique.
    #[test]
    #[ignore = "demande une carte graphique"]
    fn image_d_un_ecran_pivote() {
        let gpu = Gpu::new(&win::monitors().unwrap()[0].adapter).unwrap();
        // Un seul coin clair, en haut à gauche de la dalle.
        let (w, h) = (256u32, 128u32);
        let px: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 && i / w < h / 2 { [255; 4] } else { [0, 0, 0, 255] }).collect();
        let image = texture(&gpu.dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, Some(&px)).unwrap();
        for (rot, corner) in [(0, 0), (1, 1), (2, 3), (3, 2)] {
            let out = if rot % 2 == 1 { (h, w) } else { (w, h) };
            let nv12 = texture(&gpu.dev, out.0, out.1, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, None).unwrap();
            let s = gpu.source(w, h, rot, out, std::slice::from_ref(&nv12)).unwrap();
            unsafe { gpu.ctx.CopyResource(&s.desk.tex, &image) };
            gpu.convert(&s, 0).unwrap();
            let y = luma(&gpu.dev, &gpu.ctx, &nv12);
            let light = [(1, 1), (3, 1), (1, 3), (3, 3)].map(|(a, b)| y[(out.1 * b / 4 * out.0 + out.0 * a / 4) as usize] > 128);
            assert_eq!(light, [0, 1, 2, 3].map(|c| c == corner), "rotation {rot}");
        }
    }

    /// Notre conversion rend la même image que celle de Windows, à l'arrondi près.
    #[test]
    #[ignore = "demande une carte graphique"]
    fn conversion_comme_celle_de_windows() {
        let gpu = Gpu::new(&win::monitors().unwrap()[0].adapter).unwrap();
        let (w, h) = (640, 360);
        let mut n = 1u32;
        let px: Vec<u8> = (0..w * h)
            .flat_map(|_| {
                n = n.wrapping_mul(1664525).wrapping_add(1013904223);
                [(n >> 8) as u8, (n >> 16) as u8, (n >> 24) as u8, 255]
            })
            .collect();
        let image = texture(&gpu.dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, Some(&px)).unwrap();
        let result = |ours: bool| {
            let nv12 = texture(&gpu.dev, w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, None).unwrap();
            let mut s = gpu.source(w, h, 0, (w, h), std::slice::from_ref(&nv12)).unwrap();
            assert_eq!(s.converter.is_some(), gpu.nvidia);
            s.converter = s.converter.filter(|_| ours);
            s.desk.update(&gpu.ctx, &image);
            gpu.convert(&s, 0).unwrap();
            planes(&gpu.dev, &gpu.ctx, &nv12)
        };
        let (a, b) = (result(true), result(false));
        assert_eq!(a.len(), (w * h * 3 / 2) as usize);
        assert!(a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= 1));
    }

    /// Luminosité de chaque pixel d'une texture NV12.
    fn luma(dev: &ID3D11Device, c: &ID3D11DeviceContext, t: &ID3D11Texture2D) -> Vec<u8> {
        let mut o = planes(dev, c, t);
        o.truncate(o.len() * 2 / 3);
        o
    }

    /// Luminosité puis couleur d'une texture NV12.
    fn planes(dev: &ID3D11Device, c: &ID3D11DeviceContext, t: &ID3D11Texture2D) -> Vec<u8> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut s = None;
            dev.CreateTexture2D(&d, None, Some(&mut s)).unwrap();
            let s = s.unwrap();
            c.CopyResource(&s, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            c.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let row = |y| std::slice::from_raw_parts(m.pData.cast::<u8>().add(y * m.RowPitch as usize), d.Width as usize);
            let o = (0..d.Height as usize * 3 / 2).flat_map(|y| row(y).to_vec()).collect();
            c.Unmap(&s, 0);
            o
        }
    }

    /// Lit une texture BGRA depuis la mémoire vidéo.
    fn pixels(dev: &ID3D11Device, c: &ID3D11DeviceContext, t: &ID3D11Texture2D) -> Vec<u8> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut s = None;
            dev.CreateTexture2D(&d, None, Some(&mut s)).unwrap();
            let s = s.unwrap();
            c.CopyResource(&s, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            c.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let row = |y| std::slice::from_raw_parts(m.pData.cast::<u8>().add(y * m.RowPitch as usize), d.Width as usize * 4);
            let o = (0..d.Height as usize).flat_map(|y| row(y).to_vec()).collect();
            c.Unmap(&s, 0);
            o
        }
    }

    /// Le curseur posé puis effacé donne, au pixel près, l'image obtenue en repartant à
    /// chaque fois d'une copie complète du bureau. Rendu logiciel de Windows.
    #[test]
    fn curseur_sans_copie_du_bureau() {
        let (mut dev, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
            .unwrap();
        }
        let (dev, c) = (dev.unwrap(), ctx.unwrap());
        let (w, h) = (97u32, 61u32);
        let noise = |n: u32, seed: u32| -> Vec<u8> {
            (0..n).map(|i| ((i ^ seed).wrapping_mul(2_654_435_761) >> 23) as u8).collect()
        };
        let image = |seed| {
            let px = noise(w * h * 4, seed);
            texture(&dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, Some(&px)).unwrap()
        };
        let shape = |size: (u32, u32), seed| {
            let layer = |seed| {
                let px = noise(size.0 * size.1 * 4, seed);
                let t = texture(&dev, size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, Some(&px)).unwrap();
                let mut v = None;
                unsafe { dev.CreateShaderResourceView(&t, None, Some(&mut v)).unwrap() };
                v
            };
            Shape { size, normal: layer(seed), invert: layer(seed + 1) }
        };
        let painter = CursorPainter::new(&dev).unwrap();
        let images = [image(1), image(2)];
        let shapes = [shape((12, 19), 3), shape((32, 32), 5), shape((9, 40), 7)];
        let mut desk = Desk::new(&dev, w, h).unwrap();
        let mut drawn = 0;
        // (nouvelle image, curseur) : bords, sorties d'écran, formes et curseur masqué.
        let steps: [(Option<usize>, Option<(usize, (i32, i32))>); 14] = [
            (Some(0), None),
            (None, Some((0, (10, 10)))),
            (None, Some((0, (13, 11)))),
            (None, Some((1, (-5, -7)))),
            (None, Some((1, (90, 50)))),
            (None, Some((2, (40, 30)))),
            (None, Some((0, (41, 33)))),
            (None, Some((0, (200, 10)))),
            (None, Some((0, (-12, 10)))),
            (Some(1), Some((1, (20, 20)))),
            (None, None),
            (None, Some((2, (0, 0)))),
            (Some(0), Some((2, (0, 0)))),
            (None, None),
        ];
        let mut last = 0;
        for (n, (new, cursor)) in steps.into_iter().enumerate() {
            if let Some(i) = new {
                desk.update(&c, &images[i]);
                last = i;
            }
            let cursor = cursor.map(|(i, pos)| (&shapes[i], pos));
            desk.set_cursor(&dev, &c, &painter, cursor).unwrap();
            let mut full = Desk::new(&dev, w, h).unwrap();
            full.update(&c, &images[last]);
            if let Some((s, pos)) = cursor {
                painter.draw(&c, &full, s, pos);
            }
            let got = pixels(&dev, &c, &desk.tex);
            assert!(got == pixels(&dev, &c, &full.tex), "étape {n}");
            drawn += (got != pixels(&dev, &c, &images[last])) as u32;
        }
        assert_eq!(drawn, 9, "le curseur doit être visible quand il touche l'écran");
    }

    #[test]
    fn curseur_monochrome() {
        // 8x1 : noir, blanc, transparent, inversé, puis transparents.
        let i = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            Width: 8,
            Height: 2,
            Pitch: 1,
            ..Default::default()
        };
        let (w, h, n, v) = decode_shape(&i, &[0b0011_1111, 0b0101_0000]);
        assert_eq!((w, h), (8, 1));
        assert_eq!(n[..12], [0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0]);
        assert_eq!(v[8..16], [0, 0, 0, 0, 255, 255, 255, 255]);
    }
}
