//! 描いた帯の送り先
use crate::Rect;

/// 送った窓 1 つの内訳。見積もりに使う
#[derive(Clone, Copy, Debug, Default)]
pub struct Window {
    pub rect: Rect,
    /// 光を補間した画素
    pub light_px: u32,
    /// 計算した光の格子
    pub cells: u32,
    /// 円の縁の光を足した画素と、その絵を作るのに計算した点
    pub ring_px: u32,
    pub ring_texels: u32,
}

/// 送り先。実機では buffer() が空いた DMA バッファを返し、flush() が転送を始める
pub trait Sink {
    fn buffer(&mut self) -> &mut [u16];
    fn flush(&mut self, w: &Window);
}
