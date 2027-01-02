function isAlertTarget(value) {
  return Boolean(value && typeof value === "object" && typeof value.kind === "string");
}

/** 同一编号收成一条。任一未知就保持未知；任一条在刻就记为在刻，并清掉走边框。空编号跳过。 */
export function mergeAlertJobsById(jobs) {
  const byId = new Map();
  for (const job of jobs) {
    const key = job?.workflowId || job?.jobId;
    if (!key) continue;
    const prev = byId.get(key);
    const engraving = !job.unknown && !job.framing;
    if (!prev) {
      byId.set(key, { ...job, engraving });
      continue;
    }
    if (job.unknown) prev.unknown = true;
    if (engraving) {
      prev.engraving = true;
      prev.framing = false;
    }
    if (!prev.workflowId && job.workflowId) prev.workflowId = job.workflowId;
    if (!isAlertTarget(prev.target) && isAlertTarget(job.target)) prev.target = job.target;
  }
  return [...byId.values()];
}
