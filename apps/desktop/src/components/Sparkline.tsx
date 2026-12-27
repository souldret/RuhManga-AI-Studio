interface SparklineProps {
  values: number[];
  max?: number;
  color: string;
  height?: number;
  label: string;
}

export function Sparkline({ values, max, color, height = 56, label }: SparklineProps) {
  const width = 260;
  const safeValues = values.length >= 2 ? values : [0, ...(values.length ? values : [0])];
  const peak = Math.max(max ?? 1, ...safeValues, 0.001);

  const points = safeValues
    .map((v, idx) => {
      const x = (idx / Math.max(1, safeValues.length - 1)) * width;
      const y = height - (Math.max(0, v) / peak) * (height - 8) - 4;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");

  return (
    <svg
      width="100%"
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      role="img"
      aria-label={label}
      style={{ display: "block", background: "var(--bg-input)", borderRadius: 6 }}
    >
      <polyline
        fill="none"
        stroke={color}
        strokeWidth="2"
        strokeLinejoin="round"
        strokeLinecap="round"
        points={points}
      />
    </svg>
  );
}
