const groups = [
  ["灯", ["light"]],
  ["开关和插座", ["switch"]],
  ["空调", ["climate"]],
  ["播放器", ["media_player"]],
  ["门锁、报警器、窗帘", ["lock", "alarm_control_panel", "cover"]],
];

export function homeGroups(entities) {
  const rows = entities.map((entity, index) => ({ entity, index }));
  return groups.map(([label, domains]) => {
    const items = rows.filter(({ entity }) => domains.includes(entity.entity_id.split(".")[0]));
    return {
      label, items, fixed: domains.includes("lock"),
      next: items.every(({ entity }) => entity.policy === "allow") ? "ask" : "allow",
    };
  }).filter(({ items }) => items.length);
}

export function deviceName(item) {
  const name = item.alias || item.name;
  const short = item.entity_id.split(".").pop();
  return name ? name.replaceAll(item.entity_id, short) : short;
}

export const needsConfirmation = (devices, policy) =>
  policy === "allow" && devices.some((device) => !device.direct_confirmed);
