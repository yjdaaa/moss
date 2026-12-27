export function normalizeMakeTool(tool) {
  const raw = String(tool || "").toLowerCase().trim();
  if (raw === "file" || raw === "gcode") return "gcode";
  if (raw === "image" || raw === "photo") return "image";
  if (raw === "draw") return "draw";
  return "text";
}
