import { useCallback, useEffect, useState } from "react";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";

export function useKnowledge() {
  const [roots, setRoots] = useState([]);
  const [loaded, setLoaded] = useState(false);
  const [busyId, setBusyId] = useState("");
  const [picking, setPicking] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [result, setResult] = useState(null);

  const load = useCallback(async () => {
    const res = await voiceApi.contextManage({ action: "knowledge_list" });
    setRoots(Array.isArray(res?.roots) ? res.roots : []);
    setLoadError("");
    setLoaded(true);
  }, []);

  useEffect(() => {
    let alive = true;
    voiceApi.contextManage({ action: "knowledge_list" })
      .then((res) => {
        if (!alive) return;
        setRoots(Array.isArray(res?.roots) ? res.roots : []);
        setLoaded(true);
      })
      .catch((e) => {
        if (alive) setLoadError(e?.message || "本地知识库状态读取失败");
      });
    return () => { alive = false; };
  }, []);

  const pickFolder = async () => {
    setPicking(true);
    setResult(null);
    try {
      const added = await voiceApi.contextPickFolder();
      if (added) {
        await load();
        setResult({
          ok: true,
          text: `已挂载「${added.label || "新知识库"}」：索引 ${added.files ?? 0} 个文件（${added.directories ?? 0} 个目录）`,
        });
      }
    } catch (e) {
      setResult({ ok: false, text: e?.message || "添加资料文件夹失败" });
    } finally {
      setPicking(false);
    }
  };

  const toggleRoot = async (root, enabled) => {
    const prevEnabled = root.enabled;
    setBusyId(root.id);
    setResult(null);
    setRoots((current) => current.map((item) => (item.id === root.id ? { ...item, enabled } : item)));
    try {
      const updated = await voiceApi.contextManage({
        action: "knowledge_toggle",
        id: root.id,
        revision: root.revision,
        enabled,
      });
      setRoots((current) => current.map((item) => (item.id === root.id ? { ...item, ...updated } : item)));
      setResult({ ok: true, text: `${enabled ? "已挂载" : "已停用"}「${root.label}」` });
    } catch (e) {
      setRoots((current) => current.map((item) => (item.id === root.id ? { ...item, enabled: prevEnabled } : item)));
      setResult({ ok: false, text: e?.message || "切换知识库状态失败" });
      await load().catch(() => {});
    } finally {
      setBusyId("");
    }
  };

  const reindexRoot = async (root) => {
    setBusyId(root.id);
    setResult(null);
    try {
      const report = await voiceApi.contextManage({ action: "knowledge_reindex", id: root.id });
      await load();
      setResult({ ok: true, text: `「${root.label}」已更新索引：${report?.files ?? 0} 个文件` });
    } catch (e) {
      setResult({ ok: false, text: e?.message || "重建知识库索引失败" });
    } finally {
      setBusyId("");
    }
  };

  const removeRoot = async (root) => {
    const ok = await showConfirm(`移除知识库「${root.label}」？只会清除索引，不会删除磁盘上的原始文件。`, {
      title: "移除知识库", tone: "warning", danger: true, confirmText: "移除",
    });
    if (!ok) return;
    setBusyId(root.id);
    setResult(null);
    try {
      await voiceApi.contextManage({ action: "knowledge_remove", id: root.id, revision: root.revision });
      await load();
      setResult({ ok: true, text: `已移除「${root.label}」` });
    } catch (e) {
      setResult({ ok: false, text: e?.message || "移除知识库失败" });
    } finally {
      setBusyId("");
    }
  };

  return { roots, loaded, busyId, picking, loadError, result, pickFolder, toggleRoot, reindexRoot, removeRoot };
}
