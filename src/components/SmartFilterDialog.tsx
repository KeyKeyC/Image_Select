import { useMemo, useState } from "react";
import { Bookmark, ListFilter, Plus, Trash2, X } from "lucide-react";
import type { MediaItem } from "../types";
import {
  CHOICES, EXAMPLES, FIELD_LABELS, MATCH_MODES, MAX_PRESETS, MAX_RULES, OP_LABELS, PRESET_KEY,
  compileFilter, initialRule, operatorsFor, parsePresets, validFilter, validRule,
  type Field, type Operator, type Preset, type Rule, type SmartFilter,
} from "../utils/smartFilters";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";
import { MediaThumb } from "./MediaThumb";

const inputStyle = "h-9 rounded-lg px-3 bg-[var(--cds-fill-secondary)] text-[13px] min-w-0 text-[var(--cds-text-primary)]";
const muted = "text-[12.5px] text-[var(--cds-text-muted)]";

function readStore() {
  try {
    const raw = localStorage.getItem(PRESET_KEY);
    return { raw, list: parsePresets(raw), locked: false };
  } catch {
    return { raw: null, list: [], locked: true };
  }
}

interface Props {
  items: MediaItem[];
  active: SmartFilter | null;
  onlyBursts: boolean;
  onApply: (filter: SmartFilter | null) => void;
  onClose: () => void;
}

export function SmartFilterDialog({ active, items, onlyBursts, onApply, onClose }: Props) {
  const [draft, setDraft] = useState<SmartFilter>(() => active ?? { mode: "all", rules: [initialRule("status")] });
  const [store, setStore] = useState(readStore);
  const [chosen, setChosen] = useState("");
  const [name, setName] = useState("");
  const [confirm, setConfirm] = useState<"replace" | "remove" | null>(null);
  const [note, setNote] = useState("");
  const results = useMemo(() => validFilter(draft) ? items.filter(compileFilter(draft)) : null, [items, draft]);

  function dismiss() {
    setNote("");
    setConfirm(null);
  }
  function edit(next: SmartFilter) {
    dismiss();
    setChosen("");
    setDraft(next);
  }
  function row(index: number, value: Rule) {
    edit({ ...draft, rules: draft.rules.map((r, i) => i === index ? value : r) });
  }
  function load(preset: Preset, saved: boolean) {
    edit({ mode: preset.mode, rules: preset.rules });
    setChosen(saved ? preset.name : "");
    setName(preset.name);
  }
  function persist(remove = false) {
    const key = remove ? chosen : name.trim();
    if (!key || store.locked || (!remove && !results)) return;
    const exists = store.list.some(p => p.name === key);
    if ((remove || exists) && confirm !== (remove ? "remove" : "replace")) {
      setConfirm(remove ? "remove" : "replace");
      return;
    }
    const next = store.list.filter(p => p.name !== key);
    if (!remove) next.unshift({ name: key, mode: draft.mode, rules: draft.rules });
    dismiss();
    if (next.length > MAX_PRESETS) {
      setNote(`最多保存 ${MAX_PRESETS} 个方案，请先移除旧方案。`);
      return;
    }
    try {
      if (localStorage.getItem(PRESET_KEY) !== store.raw) {
        setStore(readStore());
        setChosen("");
        setNote("方案已在其他窗口更新，请核对后重试。");
        return;
      }
      const raw = JSON.stringify(next);
      localStorage.setItem(PRESET_KEY, raw);
      setStore({ raw, list: next, locked: false });
      setChosen(remove ? "" : key);
      if (remove && name.trim() === key) setName("");
      setNote(remove ? "已移除方案，当前条件仍可编辑。" : "已保存到本机，点击应用筛选后生效。");
    } catch {
      setNote("本机存储不可用，方案未写入。仍可使用本次筛选。");
    }
  }

  return (
    <CdsDialog title="组合筛选" titleId="smart-filter-title" size="lg" icon={<ListFilter size={19} />}
      subtitle={onlyBursts ? "按当前目录、侧栏和搜索结果预览，应用后退出仅看连拍" : "在当前目录、侧栏和搜索结果中进一步筛选"}
      closeLabel="关闭组合筛选" onClose={onClose}
      bodyClassName="!py-4"
      footer={<>
        <div className="flex gap-3 items-center min-w-0">
          <div aria-live="polite" className="text-[13px] tabular-nums">
            {results ? <>匹配 <strong className="text-lg">{results.length}</strong> / {items.length} 项</> : "请补全筛选条件"}
          </div>
          {results?.slice(0, 4).map(item => (
            <div key={item.id} className="w-10 h-10 rounded-md overflow-hidden bg-black/10" title={item.base_name}>
              <MediaThumb item={item} className="w-full h-full" />
            </div>
          ))}
        </div>
        <div className="flex gap-2">
          {active && <CdsButton variant="ghost" onClick={() => onApply(null)}>清除组合筛选</CdsButton>}
          <CdsButton variant="primary" disabled={!results} onClick={() => onApply(draft)}>应用筛选</CdsButton>
        </div>
      </>}>
      <div className="flex items-center flex-wrap gap-2 mb-4">
        <span className={muted}>常用条件</span>
        {EXAMPLES.map(p => (
          <CdsButton key={p.name} size="xs" variant="secondary" pill onClick={() => load(p, false)}>{p.name}</CdsButton>
        ))}
      </div>
      <div className="flex items-center justify-between mb-3">
        <div className="flex gap-3 items-center">
          <select className={inputStyle} aria-label="匹配方式" value={draft.mode}
            onChange={e => edit({ ...draft, mode: e.target.value as SmartFilter["mode"] })}>
            {Object.entries(MATCH_MODES).map(([k, label]) => <option key={k} value={k}>{label}</option>)}
          </select>
          <span className={muted}>{draft.rules.length} / {MAX_RULES} 条条件</span>
        </div>
        <CdsButton icon={<Plus size={15} />} size="sm" variant="ghost"
          disabled={draft.rules.length >= MAX_RULES}
          onClick={() => edit({ ...draft, rules: [...draft.rules, initialRule("rating")] })}>添加条件</CdsButton>
      </div>
      <div className="space-y-2">
        {draft.rules.map((rule, i) => {
          const ops = operatorsFor(rule.field);
          const choices = CHOICES[rule.field];
          const label = `条件 ${i + 1}`;
          return (
            <div key={i} className="grid grid-cols-[1.1fr_1fr_2fr_32px] gap-2 items-center">
              <select aria-label={label + " 字段"} className={inputStyle} value={rule.field}
                onChange={e => row(i, initialRule(e.target.value as Field))}>
                {Object.entries(FIELD_LABELS).map(([k, title]) => <option key={k} value={k}>{title}</option>)}
              </select>
              <select aria-label={label + " 关系"} className={inputStyle} value={rule.op} disabled={ops.length === 1}
                onChange={e => row(i, { ...rule, op: e.target.value as Operator, value: e.target.value === "empty" ? "" : rule.value })}>
                {ops.map(k => <option key={k} value={k}>{OP_LABELS[k]}</option>)}
              </select>
              {rule.op === "empty" ? <span className={muted}>无需填写</span> : choices ? (
                <select aria-label={label + " 值"} className={inputStyle} value={rule.value}
                  onChange={e => row(i, { ...rule, value: e.target.value })}>
                  {Object.entries(choices).map(([k, title]) => <option key={k} value={k}>{title}</option>)}
                </select>
              ) : (
                <input aria-label={label + " 值"} aria-invalid={!validRule(rule)}
                  type={rule.field === "date" ? "date" : "text"} maxLength={180}
                  inputMode={rule.field === "size" ? "decimal" : undefined}
                  placeholder={rule.field === "size" ? "输入非负数，配对按合计大小" : "输入文字，不区分大小写"}
                  className={inputStyle} value={rule.value} onChange={e => row(i, { ...rule, value: e.target.value })} />
              )}
              <CdsButton variant="ghost" size="iconSm" icon={<X size={16} />} aria-label={"移除" + label}
                disabled={draft.rules.length === 1} onClick={() => edit({ ...draft, rules: draft.rules.filter((_, j) => i !== j) })} />
            </div>
          );
        })}
      </div>
      <div className="mt-5 pt-4 border-t border-[var(--cds-border)]">
        <div className="mb-2 flex gap-2 items-center text-[13px] font-medium">
          <Bookmark size={15} /> 本机方案
          <span className={muted}>仅保存以上条件，不保存照片和目录范围</span>
        </div>
        {store.locked ? <p className={muted}>无法读取已存方案，已暂停写入。仍可使用本次筛选。</p> :
          <div className="flex gap-2 items-center">
            <select aria-label="载入方案" className={inputStyle + " flex-1"} value={chosen}
              disabled={!store.list.length} onChange={e => {
                const preset = store.list.find(p => p.name === e.target.value);
                if (preset) load(preset, true);
              }}>
              <option value="" disabled>{store.list.length ? "载入方案…" : "暂无保存的方案"}</option>
              {store.list.map(p => <option key={p.name} value={p.name}>{p.name}</option>)}
            </select>
            <CdsButton size="iconSm" variant="ghost" aria-label="移除方案" title="移除当前选中的方案"
              disabled={!chosen} icon={<Trash2 size={15} />} onClick={() => persist(true)} />
            <input className={inputStyle + " flex-1"} maxLength={32} aria-label="方案名称" placeholder="方案名称"
              value={name} onChange={e => { dismiss(); setName(e.target.value); }} />
            <CdsButton size="sm" variant="secondary" disabled={!name.trim() || !results} onClick={() => persist()}>保存方案</CdsButton>
          </div>}
        {confirm ? <div role="alert" className="mt-2 flex items-center gap-2 text-[13px]">
          <span className="truncate flex-1">{confirm === "remove" ? `移除「${chosen}」？` : `覆盖同名方案「${name.trim()}」？`}</span>
          <CdsButton size="xs" variant="ghost" onClick={dismiss}>取消</CdsButton>
          <CdsButton size="xs" variant="danger" onClick={e => { if (e.detail < 2) persist(confirm === "remove"); }}>
            {confirm === "remove" ? "确认移除" : "确认覆盖"}
          </CdsButton>
        </div> : note && <p role="status" className={muted + " mt-2"}>{note}</p>}
      </div>
    </CdsDialog>
  );
}
