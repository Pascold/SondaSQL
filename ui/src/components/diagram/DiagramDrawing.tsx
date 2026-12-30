import { memo } from "react";

import { HEADER, MARK, ROW, type Box, type Colors, type Line, type Link, type Point } from "@/lib/diagram";
import type { Route } from "@/lib/routes";

/** Below this zoom only the names of the tables can be read. */
const NAMES_ONLY = 0.45;

/** The tables and their relations, as parts of an SVG. */
export function DiagramDrawing({
  boxes,
  lines,
  colors,
  family,
  scale = 1,
  selected = null,
  related = null,
}: {
  boxes: (Box & Point)[];
  lines: Line[];
  colors: Colors;
  family: string;
  scale?: number;
  selected?: string | null;
  /** The boxes that are not dimmed; `null` for all. */
  related?: Set<string> | null;
}) {
  const names = scale < NAMES_ONLY;
  return (
    <g fontFamily={family}>
      {lines.map(({ link, to, route }) => (
        <Relation
          key={link.id}
          link={link}
          route={route}
          color={to.hue === null ? colors.line : colors.hues[to.hue].line}
          background={colors.background}
          marks={!names}
          strong={selected !== null && (link.from === selected || link.to === selected)}
          dim={selected !== null && link.from !== selected && link.to !== selected}
        />
      ))}
      {boxes.map((box) => (
        <Table
          key={box.id}
          box={box}
          x={box.x}
          y={box.y}
          colors={colors}
          size={names ? 11 / scale : null}
          selected={box.id === selected}
          dim={related !== null && !related.has(box.id)}
        />
      ))}
    </g>
  );
}

const Relation = memo(function Relation({
  link,
  route,
  color,
  background,
  marks,
  strong,
  dim,
}: {
  link: Link;
  route: Route;
  color: string;
  background: string;
  marks: boolean;
  strong: boolean;
  dim: boolean;
}) {
  const { path, start, end } = route;
  const at = (point: typeof start, distance: number) => point.x + point.side * distance;
  const bar = (point: typeof start, distance: number) => `M${at(point, distance)} ${point.y - 5}v10`;
  return (
    <g className="group/line" opacity={dim ? 0.15 : 1} fill="none" stroke={color} strokeWidth={strong ? 2.2 : 1.4}>
      <path className="group-hover/line:[stroke-width:3px]" d={path} />
      {marks && (
        <>
          {/* Many rows, or one, on the side of the key. */}
          <path
            d={
              link.unique
                ? bar(start, 7)
                : `M${start.x} ${start.y - 5}L${at(start, 11)} ${start.y}L${start.x} ${start.y + 5}`
            }
          />
          {/* Exactly one row, or none, on the other side. */}
          <path d={bar(end, 6)} />
          {link.optional ? (
            <circle cx={at(end, 13)} cy={end.y} r={3.5} fill={background} />
          ) : (
            <path d={bar(end, 10)} />
          )}
        </>
      )}
      {/* A wide line is easier to point at. */}
      <path d={path} stroke="transparent" strokeWidth={12} pointerEvents="stroke">
        <title>{link.text}</title>
      </path>
    </g>
  );
});

const Table = memo(function Table({
  box,
  x,
  y,
  colors,
  size,
  selected,
  dim,
}: {
  box: Box;
  x: number;
  y: number;
  colors: Colors;
  /** The size of the name when only names are shown. */
  size: number | null;
  selected: boolean;
  dim: boolean;
}) {
  const hue = box.hue === null ? null : colors.hues[box.hue];
  const { width, height } = box;
  const border = selected ? colors.selected : (hue?.border ?? colors.border);
  const header = hue?.header ?? colors.header;
  const top = `M0 ${HEADER}V7a7 7 0 0 1 7-7H${width - 7}a7 7 0 0 1 7 7V${HEADER}Z`;
  // Far away the name fills the box as far as it fits.
  const far = size === null ? null : Math.min(size, height * 0.8, (width * 1.7) / Math.max(4, [...box.title].length));
  return (
    <g data-box={box.id} transform={`translate(${x} ${y})`} opacity={dim ? 0.3 : 1} style={{ cursor: "pointer" }}>
      <rect width={width} height={height} rx={7} fill={far === null ? colors.box : header} />
      {far === null && (box.rows.length > 0 ? <path d={top} fill={header} /> : <rect width={width} height={height} rx={7} fill={header} />)}
      {far !== null && (
        <text
          x={width / 2}
          y={height / 2}
          dy="0.35em"
          textAnchor="middle"
          fontSize={far}
          fontWeight={600}
          fill={box.external ? colors.muted : colors.text}
        >
          {box.title}
        </text>
      )}
      {far === null && (
        <>
          <text
            x={12}
            y={HEADER / 2}
            dy="0.35em"
            fontSize={13}
            fontWeight={600}
            fontStyle={box.external ? "italic" : undefined}
            fill={box.external ? colors.muted : colors.text}
          >
            {box.title}
          </text>
          {box.rows.map((row, k) => {
            const middle = HEADER + k * ROW + ROW / 2 + 1;
            return (
              <g key={k}>
                {row.primary && <Key x={12} y={middle} color={colors.key} />}
                {row.foreign && !row.primary && (
                  <circle cx={17} cy={middle} r={3} fill="none" stroke={colors.muted} strokeWidth={1.4} />
                )}
                <text
                  x={12 + MARK}
                  y={middle}
                  dy="0.35em"
                  fontSize={12}
                  fontWeight={row.primary ? 600 : undefined}
                  fill={colors.text}
                >
                  {row.name}
                </text>
                <text x={width - 12} y={middle} dy="0.35em" textAnchor="end" fontSize={11} fill={colors.muted}>
                  {row.type}
                </text>
              </g>
            );
          })}
        </>
      )}
      <rect
        width={width}
        height={height}
        rx={7}
        fill="none"
        stroke={border}
        strokeWidth={selected ? 2 : 1}
        strokeDasharray={box.external ? "4 3" : undefined}
      />
      <title>{box.name}</title>
    </g>
  );
});

/** A small key: part of the primary key. */
function Key({ x, y, color }: { x: number; y: number; color: string }) {
  return (
    <g transform={`translate(${x} ${y})`} fill="none" stroke={color} strokeWidth={1.5}>
      <circle cx={3} cy={0} r={2.6} />
      <path d="M5.6 0H12M9.3 0V3M12 0V3" />
    </g>
  );
}
