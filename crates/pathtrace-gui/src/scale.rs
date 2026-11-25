//! 延迟条形的比例尺。
//!
//! 为什么不用线性：局域网的 1ms 和跨网的 280ms 放在同一把线性尺上，
//! 1ms 只有 0.6px（168px 满宽时），等于看不见。开方后 1ms 有 10px、
//! 280ms 仍是满宽，量级差异保留、小值也能辨认。
//!
//! 读图约定：**条长表示量级，不表示精确倍数**；真实数值永远看旁边的数字。

/// 比例尺档位。取值刻意稀疏，避免追踪过程中比例尺频繁跳动；
/// 200 之后插 250 是因为跨网追踪最常落在 200–300ms，缺这档会让条只剩六成宽。
const STEPS: [f32; 10] = [
    5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0,
];

/// 把最大值向上取整到最近档位。
///
/// 例：`12.4 -> 20.0`、`20.0 -> 20.0`、`640.0 -> 1000.0`。
pub fn nice_ceiling(max_ms: f32) -> f32 {
    if max_ms.is_nan() || max_ms <= 0.0 {
        return STEPS[0];
    }
    if !max_ms.is_finite() {
        return STEPS[STEPS.len() - 1];
    }
    STEPS
        .iter()
        .copied()
        .find(|s| *s >= max_ms)
        .unwrap_or(STEPS[STEPS.len() - 1])
}

/// 平方根映射到 `0.0..=1.0`（占满宽度的比例）。
pub fn frac(rtt_ms: f32, scale_max: f32) -> f32 {
    if !rtt_ms.is_finite() || !scale_max.is_finite() || rtt_ms <= 0.0 || scale_max <= 0.0 {
        return 0.0;
    }
    (rtt_ms / scale_max).clamp(0.0, 1.0).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceiling_snaps_to_step() {
        assert_eq!(nice_ceiling(0.5), 5.0);
        assert_eq!(nice_ceiling(3.0), 5.0);
        assert_eq!(nice_ceiling(12.4), 20.0);
        // 正好落在档位上不应跳到下一档
        assert_eq!(nice_ceiling(20.0), 20.0);
        assert_eq!(nice_ceiling(210.0), 250.0);
        assert_eq!(nice_ceiling(640.0), 1000.0);
    }

    #[test]
    fn ceiling_clamps_absurd_values() {
        assert_eq!(nice_ceiling(9999.0), 2000.0);
        assert_eq!(nice_ceiling(-1.0), 5.0);
        assert_eq!(nice_ceiling(f32::NAN), 5.0);
        assert_eq!(nice_ceiling(f32::INFINITY), 2000.0);
    }

    #[test]
    fn frac_is_root_scaled() {
        // 满宽
        assert!((frac(280.0, 280.0) - 1.0).abs() < 1e-5);
        // 开方而非线性：1/280 的线性占比是 0.0036，开方后是 0.0598
        let f = frac(1.0, 280.0);
        assert!((f - (1.0f32 / 280.0).sqrt()).abs() < 1e-5);
        assert!(f > 0.05 && f < 0.07);
        // 4 倍延迟 -> 2 倍条长，这是开方尺的可读特性
        let a = frac(25.0, 100.0);
        let b = frac(100.0, 100.0);
        assert!((b / a - 2.0).abs() < 1e-4);
    }

    #[test]
    fn frac_handles_degenerate_input() {
        assert_eq!(frac(0.0, 100.0), 0.0);
        assert_eq!(frac(-5.0, 100.0), 0.0);
        assert_eq!(frac(50.0, 0.0), 0.0);
        assert_eq!(frac(f32::NAN, 100.0), 0.0);
        // 超过比例尺上限时截断，不溢出容器
        assert_eq!(frac(500.0, 100.0), 1.0);
    }
}
