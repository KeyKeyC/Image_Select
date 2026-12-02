import { Keyboard, X } from "lucide-react";
import { MOD_KEY } from "../utils/platform";

interface ShortcutsModalProps {
  onClose: () => void;
}

const GROUPS = [
  {
    title: "筛片与标记",
    items: [
      { keys: ["P", "1"], desc: "保留当前（或多选）素材" },
      { keys: ["X", "2"], desc: "去除当前（或多选）素材" },
      { keys: ["U", "0"], desc: "重置为待审核" },
      { keys: ["T"], desc: "聚焦标签输入框（回车留在本页）" },
      { keys: [`${MOD_KEY} + Z`], desc: "撤销上一步标记/打标" },
      { keys: [`${MOD_KEY} + Shift + Z`], desc: "重做操作" },
    ],
  },
  {
    title: "浏览、缩放与对比",
    items: [
      { keys: ["←", "→"], desc: "切换上一张 / 下一张（底栏胶片条可用滚轮左右浏览）" },
      { keys: ["G"], desc: "在网格相册与大图精审间切换" },
      { keys: ["C"], desc: "进入并排同步对比模式" },
      { keys: ["Z", "双击 / 滚轮"], desc: "以光标为中心放大或适应窗口" },
      { keys: ["Space"], desc: "播放 / 暂停视频" },
    ],
  },
  {
    title: "多选与快速调用",
    items: [
      { keys: [`${MOD_KEY} + 点击`], desc: "增减多选（网格与胶片条通用）" },
      { keys: ["Shift + 点击"], desc: "连续范围多选" },
      { keys: [`${MOD_KEY} + A`], desc: "全选当前筛选结果" },
      { keys: ["Esc"], desc: "取消多选 / 复位放大" },
      { keys: [`${MOD_KEY} + C`], desc: "复制选中文件到系统剪贴板" },
    ],
  },
];

export function ShortcutsModal({ onClose }: ShortcutsModalProps) {
  return (
    <div
      className="fixed inset-0 z-50 bg-black/50 backdrop-blur-sm flex items-center justify-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="shortcuts-title"
      onClick={onClose}
    >
      <div
        className="liquid-glass w-full max-w-2xl rounded-2xl p-5 space-y-4"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-[var(--cds-alpha-2)] pb-3">
          <div className="flex items-center gap-2">
            <Keyboard className="w-4 h-4 text-[#c6613f]" />
            <h2
              id="shortcuts-title"
              className="text-sm font-semibold text-[var(--cds-text-primary)]"
            >
              键盘流快捷键速查
            </h2>
          </div>
          <button
            type="button"
            aria-label="关闭快捷键弹窗"
            onClick={onClose}
            className="cds-press w-7 h-7 rounded-full flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-1)] cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
          {GROUPS.map((group) => (
            <div key={group.title} className="space-y-2.5">
              <div className="text-[11px] font-medium text-[#c6613f]">
                {group.title}
              </div>
              <div className="space-y-2">
                {group.items.map((item) => (
                  <div
                    key={item.desc}
                    className="flex flex-col gap-1 p-2 rounded-xl bg-[var(--cds-alpha-1)]"
                  >
                    <div className="flex flex-wrap gap-1">
                      {item.keys.map((k) => (
                        <kbd key={k}>{k}</kbd>
                      ))}
                    </div>
                    <span className="text-[11px] text-[var(--cds-text-secondary)] leading-snug">
                      {item.desc}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
