import {
  Blocks,
  Camera,
  ChartPie,
  ImageDown,
  Images,
  Layers,
  LayoutGrid,
  LibraryBig,
  Palette,
  Pipette,
  Puzzle,
  Repeat2,
  Ruler,
  Save,
  Scan,
  Zap,
  type LucideIcon,
} from "lucide-react";

const MAP: Record<string, LucideIcon> = {
  pipette: Pipette,
  palette: Palette,
  repeat: Repeat2,
  "chart-pie": ChartPie,
  "image-down": ImageDown,
  "image-search": Images,
  images: Images,
  layers: Layers,
  scan: Scan,
  "layout-grid": LayoutGrid,
  library: LibraryBig,
  ruler: Ruler,
  camera: Camera,
  blocks: Blocks,
  save: Save,
  zap: Zap,
};

export function PluginIcon({ name, className }: { name?: string | null; className?: string }) {
  const Icon = (name && MAP[name]) || Puzzle;
  return <Icon className={className ?? "h-5 w-5"} />;
}