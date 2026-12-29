import { Keyboard } from "lucide-react";
import { MOD_KEY } from "../utils/platform";
import { CdsDialog } from "./CdsDialog";

interface ShortcutsModalProps {
  onClose: () => void;
}

const GROUPS = [
  {
    title: "筛片、星级与标注",
    items: [
      { keys: ["P", "1"], desc: "保留当前（或多选）素材" },
      { keys: ["X", "2"], desc: "去除当前（或多选）素材" },
      { keys: ["U", "0"], desc: "重置为待审核" },
      { keys: ["Shift + 1~5"], desc: "设置 1~5 星评级（Shift+0 清除）" },
      { keys: ["F1–F5"], desc: "红、黄、绿、蓝、紫色标，再按同色清除" },
      { keys: ["T"], desc: "聚焦标签输入框（回车留在本页）" },
      { keys: [MOD_KEY + " + F"], desc: "组合筛选、保存或载入本机方案" },
      { keys: [`${MOD_KEY} + Z`], desc: "撤销上一步标记/星级/色标" },
      { keys: [`${MOD_KEY} + Shift + Z`], desc: "重做操作" },
    ],
  },
  {
    title: "浏览、缩放、对焦与曝光",
    items: [
      { keys: ["←", "→", "↑", "↓"], desc: "网格方向键 / 大图上下翻页，Enter 进大图" },
      { keys: ["G", "C"], desc: "切换网格/大图 (G) 或进入并排对比 (C)" },
      { keys: ["D"], desc: "精确查重、以图找相似或返回查找结果" },
      { keys: ["V"], desc: "多选后逐轮优选，固定参考图时只读对比" },
      { keys: ["1–4", "0"], desc: "优选中切换并排 / 滑动 / 叠加 / 差异，0 复位" },
      { keys: ["←", "→", "Backspace"], desc: "逐轮选择 A / B 或撤回上一步" },
      { keys: ["B"], desc: "导出离线选片册、编号联系表或核对客户回单" },
      { keys: ["Tab"], desc: "开关客户选片模式，多选时仅展示所选素材" },
      { keys: ["Space"], desc: "客户模式播放或暂停照片幻灯片，可调速、循环" },
      { keys: ["Z", "L", "K"], desc: "光标缩放 (Z)、悬停放大镜 (L)、1:1 焦点特写 (K)" },
      { keys: ["F", "J", "E"], desc: "合焦辅助 (F)、过曝斑马纹 (J)、暗部提亮 (E)" },
      { keys: ["R", "Shift + R"], desc: "顺时针 / 逆时针旋转 90°（无损）" },
      { keys: ["Alt + 拖拽"], desc: "并排对比模式下独立微调单张构图对齐" },
      { keys: ["点击 + Enter"], desc: "并排对比选中最佳一张，保留所选并去除其余" },
    ],
  },
  {
    title: "多选与快速调用",
    items: [
      { keys: [`${MOD_KEY} + 点击`], desc: "增减多选（网格与胶片条通用）" },
      { keys: ["Shift + 点击"], desc: "连续范围多选" },
      { keys: [`${MOD_KEY} + A`], desc: "全选当前筛选结果" },
      { keys: ["Esc"], desc: "退出客户模式 / 取消多选 / 还原放大 / 返回网格或对比" },
      { keys: [`${MOD_KEY} + C`], desc: "复制选中文件到系统剪贴板" },
      { keys: ["Space"], desc: "播放 / 暂停视频" },
    ],
  },
];

export function ShortcutsModal({ onClose }: ShortcutsModalProps) {
  return (
    <CdsDialog
      size="lg"
      titleId="shortcuts-title"
      title="键盘流快捷键速查"
      subtitle="在任意视图中按 Esc 关闭此面板，按 ? 随时呼出"
      icon={<Keyboard className="w-4 h-4" />}
      closeLabel="关闭快捷键弹窗"
      onClose={onClose}
    >
      <div className="grid grid-cols-1 md:grid-cols-3 gap-5">
        {GROUPS.map((group) => (
          <div key={group.title} className="space-y-3">
            <div className="text-[12.5px] font-semibold text-[var(--cds-text-accent)] tracking-wide">
              {group.title}
            </div>
            <div className="space-y-2">
              {group.items.map((item) => (
                <div
                  key={item.desc}
                  className="flex flex-col gap-2 p-3 rounded-xl bg-[var(--cds-surface-1)]"
                  style={{ boxShadow: "var(--cds-panel-shadow)" }}
                >
                  <div className="flex flex-wrap gap-1.5">
                    {item.keys.map((k) => (
                      <kbd key={k}>{k}</kbd>
                    ))}
                  </div>
                  <span className="text-[12.5px] text-[var(--cds-text-secondary)] leading-snug">
                    {item.desc}
                  </span>
                </div>
              ))}
            </div>
          </div>
        ))}
      </div>
    </CdsDialog>
  );
}
