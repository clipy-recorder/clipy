/**
 * The animated picture at the top of each tip card. Markup and CSS only
 * (`tips.css`), no image files. Each picture names the user's real keys.
 */
import { useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { isCombination } from "../../lib/hotkey";
import type { DesktopT } from "../../lib/messages";
import {
  HELLO,
  POINTER_KEY,
  escLabel,
  hasKey,
  hotkeyCaps,
  talkKeyFor,
  talkKeycap,
  type TipCopyInput,
  type TipHotkeys,
  type TipPlatform,
} from "./tipKeys";

/** True while the system asks for reduced motion (live, for the SVG's SMIL motion). */
export function useReducedMotion(): boolean {
  const query = "(prefers-reduced-motion: reduce)";
  const [reduced, setReduced] = useState(
    () => typeof window !== "undefined" && !!window.matchMedia?.(query).matches,
  );
  useEffect(() => {
    const media = window.matchMedia?.(query);
    if (!media) return;
    const update = () => setReduced(media.matches);
    update();
    media.addEventListener?.("change", update);
    return () => media.removeEventListener?.("change", update);
  }, []);
  return reduced;
}

// ── Small parts ──────────────────────────────────────────────────────────

type KeyAnim = "hold" | "double" | "tap" | "none";

function Key({
  main,
  sub,
  wide,
  size = "md",
  anim = "none",
  delay,
  space,
  dashed,
  children,
}: {
  main: string;
  sub?: string | null;
  wide?: boolean;
  size?: "md" | "sm";
  anim?: KeyAnim;
  delay?: string;
  space?: boolean;
  dashed?: boolean;
  children?: ReactNode;
}) {
  const classes = [
    "tip-key",
    wide ? "is-wide" : "",
    size === "sm" ? "is-sm" : "",
    space ? "is-space" : "",
    dashed ? "is-dashed tip-pick" : "",
    anim !== "none" ? `tip-anim-${anim}` : "",
  ]
    .filter(Boolean)
    .join(" ");
  return (
    <span className={classes} style={delay ? ({ "--tip-delay": delay } as CSSProperties) : undefined}>
      <span>{main}</span>
      {sub && size === "md" && <span className="tip-key-sub">{sub}</span>}
      {children}
    </span>
  );
}

function TalkKey({
  keyName,
  platform,
  t,
  anim,
  size,
}: {
  keyName: string;
  platform: TipPlatform;
  t: DesktopT;
  anim?: KeyAnim;
  size?: "md" | "sm";
}) {
  const cap = talkKeycap(keyName, platform, t);
  return <Key main={cap.main} sub={cap.sub} wide={cap.wide} anim={anim} size={size} />;
}

/** A stored hotkey as a row of small keycaps that press one after another. */
function HotkeyCaps({ hotkey, platform, delay = 0 }: { hotkey: string; platform: TipPlatform; delay?: number }) {
  const caps = hotkeyCaps(hotkey, platform);
  return (
    <span className="tip-caps">
      {caps.map((cap, i) => (
        <Key
          key={`${cap}-${i}`}
          main={cap}
          size="sm"
          wide={cap.length > 2}
          delay={`${delay + i * 0.06}s`}
        />
      ))}
    </span>
  );
}

function Wave({ bars = 7 }: { bars?: number }) {
  return (
    <span className="tip-wave" aria-hidden>
      {Array.from({ length: bars }, (_, i) => (
        <span key={i} />
      ))}
    </span>
  );
}

function FileChip({ children }: { children?: ReactNode }) {
  return (
    <span className="tip-file">
      <svg width="10" height="12" viewBox="0 0 10 12" fill="none" aria-hidden>
        <path d="M1.5 1h4.3L8.5 3.7V11h-7V1Z" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
        <path d="M5.5 1v3h3" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
      </svg>
      {children ?? "recording.arec"}
    </span>
  );
}

function Arrow() {
  return (
    <svg className="tip-arrow" width="18" height="12" viewBox="0 0 18 12" fill="none" aria-hidden>
      <path d="M1 6h15m0 0-4.5-4.5M16 6l-4.5 4.5" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function Check({ size = 11 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 12 12" fill="none" aria-hidden>
      <path d="m2.2 6.3 2.4 2.4 5.2-5.4" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function MicGlyph() {
  return (
    <svg width="8" height="10" viewBox="0 0 8 10" fill="none" aria-hidden>
      <rect x="2.3" y="0.8" width="3.4" height="5.4" rx="1.7" fill="currentColor" />
      <path d="M1 4.8a3 3 0 0 0 6 0M4 7.8v1.4" stroke="currentColor" strokeWidth="1.1" strokeLinecap="round" />
    </svg>
  );
}

function TextGlyph() {
  return (
    <svg width="8" height="8" viewBox="0 0 8 8" fill="none" aria-hidden>
      <path d="M1 1.5h6M1 4h6M1 6.5h3.5" stroke="currentColor" strokeWidth="1.1" strokeLinecap="round" />
    </svg>
  );
}

// ── One picture per tip ─────────────────────────────────────────────────

interface ArtProps {
  tip: TipCopyInput;
  hotkeys: TipHotkeys;
  t: DesktopT;
  reducedMotion: boolean;
}

function TalkIntroArt({ tip, t }: ArtProps) {
  if (!hasKey(tip.showKey)) {
    return (
      <div className="tip-stage">
        <Key main="?" dashed />
        <Arrow />
        <div className="tip-col" style={{ alignItems: "flex-start", gap: 6 }}>
          <span className="tip-setting-tab">{t("tips.art.shortcuts")}</span>
          <div className="tip-setting">
            <span>{t("tips.art.talk")}</span>
            <span className="tip-setting-field">{t("tips.art.pickKey")}</span>
          </div>
        </div>
      </div>
    );
  }
  return (
    <div className="tip-stage tip-intro">
      <TalkKey keyName={tip.showKey} platform={tip.platform} t={t} anim="hold" />
      <Arrow />
      <div className="tip-swap">
        <span className="tip-pill tip-intro-pill">
          <span className="tip-dot" />
          <Wave />
          <span>{t("tips.art.listening")}</span>
        </span>
        <div className="tip-field tip-intro-field">
          <span className="tip-field-line">
            <span className="tip-prompt">›</span>
            <span className="tip-typed">{t("tips.art.typed")}</span>
          </span>
          <FileChip />
        </div>
      </div>
    </div>
  );
}

function HandsFreeArt({ tip, t }: ArtProps) {
  const key = talkKeyFor(tip);
  const cap = talkKeycap(key, tip.platform, t);
  const space = tip.spaceHandsFree && key === (tip.talkKey ?? tip.showKey);
  const badge = (
    <span className="tip-pill tip-handsfree-badge">
      <span className="tip-dot" />
      <Wave bars={5} />
      <span>{t("tips.art.handsFree")}</span>
    </span>
  );
  if (space) {
    return (
      <div className="tip-stage tip-handsfree" style={{ flexDirection: "column", gap: 10 }}>
        <div className="tip-row" style={{ gap: 10 }}>
          <Key main={cap.main} sub={cap.sub} wide={cap.wide} size="sm" anim="double">
            <span className="tip-ripple" />
            <span className="tip-ripple is-second" />
            <span className="tip-times">×2</span>
          </Key>
          <span className="tip-word">{t("tips.art.or")}</span>
          <span className="tip-row tip-space-combo" style={{ gap: 5 }}>
            <Key main={cap.main} wide={cap.wide} size="sm" />
            <span className="tip-plus">+</span>
            <Key main={t("tips.keyNames.space")} size="sm" space />
          </span>
        </div>
        {badge}
      </div>
    );
  }
  return (
    <div className="tip-stage tip-handsfree">
      <Key main={cap.main} sub={cap.sub} wide={cap.wide} anim="double">
        <span className="tip-ripple" />
        <span className="tip-ripple is-second" />
        <span className="tip-times">×2</span>
      </Key>
      <Arrow />
      {badge}
    </div>
  );
}

function HandsFreeStopArt({ tip, t }: ArtProps) {
  const key = talkKeyFor(tip);
  const cap = talkKeycap(key, tip.platform, t);
  return (
    <div className="tip-stage tip-stop" style={{ flexDirection: "column", gap: 11 }}>
      <span className="tip-pill">
        <span className="tip-dot" />
        <Wave />
        <span>{t("tips.art.handsFree")}</span>
        <span className="tip-timer">0:42</span>
      </span>
      <div className="tip-row" style={{ gap: 18 }}>
        <span className="tip-outcome">
          <Key main={cap.main} wide={cap.wide} size="sm" anim="tap" delay="0s" />
          <span className="tip-outcome-label" style={{ "--tip-delay": "0s" } as CSSProperties}>
            {t("tips.art.paste")}
          </span>
        </span>
        <span className="tip-outcome">
          <Key main={escLabel(tip.platform, t)} size="sm" wide anim="tap" delay="2.2s" />
          <span className="tip-outcome-label" style={{ "--tip-delay": "2.2s" } as CSSProperties}>
            {t("tips.art.discard")}
          </span>
        </span>
      </div>
    </div>
  );
}

/** The path the pointer and its trail follow over the mini screen. */
const TRAIL = "M 22 74 C 48 30, 78 30, 98 56 S 150 82, 168 44";

function PointArt({ tip, t, reducedMotion }: ArtProps) {
  return (
    <div className="tip-stage tip-point">
      <TalkKey keyName={POINTER_KEY} platform={tip.platform} t={t} anim="hold" />
      <div className="tip-screen">
        <div className="tip-screen-bar">
          <span />
          <span />
          <span />
        </div>
        <span className="tip-block" style={{ left: 12, top: 24, width: 70, height: 8 }} />
        <span className="tip-block" style={{ left: 12, top: 38, width: 52, height: 8 }} />
        <span className="tip-block" style={{ left: 110, top: 24, width: 78, height: 30 }} />
        <span className="tip-block is-target" style={{ left: 146, top: 62, width: 42, height: 18 }} />
        <svg className="tip-trail" viewBox="0 0 200 92" aria-hidden>
          <defs>
            <linearGradient id="tip-trail-grad" x1="0" y1="0" x2="1" y2="0">
              <stop offset="0" stopColor="#FF4D29" stopOpacity="0.15" />
              <stop offset="0.5" stopColor="#FF4D29" />
              <stop offset="1" stopColor="#FF2778" />
            </linearGradient>
            <filter id="tip-trail-glow" x="-20%" y="-40%" width="140%" height="180%">
              <feGaussianBlur stdDeviation="2.6" />
            </filter>
          </defs>
          <path
            className="tip-trail-path"
            d={TRAIL}
            pathLength={1}
            fill="none"
            stroke="#FF4D29"
            strokeOpacity="0.55"
            strokeWidth="7"
            strokeLinecap="round"
            filter="url(#tip-trail-glow)"
          />
          <path
            className="tip-trail-path"
            d={TRAIL}
            pathLength={1}
            fill="none"
            stroke="url(#tip-trail-grad)"
            strokeWidth="3"
            strokeLinecap="round"
          />
          <g transform={reducedMotion ? "translate(168 44)" : undefined}>
            {!reducedMotion && (
              <animateMotion
                dur="3.6s"
                repeatCount="indefinite"
                path={TRAIL}
                keyPoints="0;0;1;1"
                keyTimes="0;0.04;0.55;1"
                calcMode="spline"
                keySplines="0 0 1 1;0.42 0 0.58 1;0 0 1 1"
              />
            )}
            <path
              d="M0 0 L0 13 L3.4 9.8 L5.8 15 L8 14 L5.7 8.9 L10.2 8.7 Z"
              fill="#0A0D16"
              stroke="#fff"
              strokeWidth="1.2"
              strokeLinejoin="round"
            />
          </g>
        </svg>
      </div>
    </div>
  );
}

function PastedArt({ t }: ArtProps) {
  return (
    <div className="tip-stage tip-pasted" style={{ gap: 10 }}>
      <div className="tip-field" style={{ width: 236 }}>
        <span className="tip-field-line">
          <span className="tip-prompt">›</span>
          <span className="tip-typed tip-type">{t("tips.art.typed")}</span>
          <span className="tip-caret" />
        </span>
        <span className="tip-row" style={{ gap: 6 }}>
          <FileChip />
          <span className="tip-chip is-flash tip-agent-eye">
            <Check />
            {t("tips.art.agent")}
          </span>
        </span>
      </div>
    </div>
  );
}

function DictateArt({ tip, t }: ArtProps) {
  return (
    <div className="tip-stage tip-dictate">
      <TalkKey keyName={tip.dictateKey} platform={tip.platform} t={t} anim="hold" />
      <Arrow />
      <div className="tip-col" style={{ gap: 9 }}>
        <span className="tip-pill tip-dictate-pill">
          <span className="tip-dot" />
          <Wave />
        </span>
        <div className="tip-field" style={{ width: 188 }}>
          <span className="tip-field-line">
            <span className="tip-typed tip-type">{t("tips.art.dictated")}</span>
          </span>
        </div>
      </div>
    </div>
  );
}

function DictateOffArt({ t }: ArtProps) {
  return (
    <div className="tip-stage">
      <Key main="?" dashed />
      <Arrow />
      <div className="tip-col" style={{ alignItems: "flex-start", gap: 6 }}>
        <span className="tip-setting-tab">{t("tips.art.shortcuts")}</span>
        <div className="tip-setting">
          <span>{t("shortcuts.talk.dictateLabel")}</span>
          <span className="tip-setting-field">{t("tips.art.pickKey")}</span>
        </div>
      </div>
    </div>
  );
}

function LearnArt({ t }: ArtProps) {
  return (
    <div className="tip-stage tip-learn" style={{ flexDirection: "column", gap: 10 }}>
      <div className="tip-field" style={{ width: 210 }}>
        <span className="tip-field-line" style={{ fontSize: 12 }}>
          <span>{t("tips.art.learnedLine")}</span>
          <span className="tip-learn-word">
            <span className="tip-learn-before">{t("tips.art.learnedBefore")}</span>
            <span className="tip-learn-after">{t("tips.art.learnedAfter")}</span>
          </span>
        </span>
      </div>
      <span className="tip-chip tip-learn-chip is-flash">
        <Check />
        {t("tips.art.learned")}
        <span style={{ opacity: 0.85, fontWeight: 600 }}>
          · <span style={{ textDecoration: "line-through" }}>{t("tips.art.learnedBefore")}</span> →{" "}
          {t("tips.art.learnedAfter")}
        </span>
      </span>
    </div>
  );
}

function LanguagesArt({ tip }: ArtProps) {
  return (
    <div className="tip-stage" style={{ gap: 10 }}>
      <span className="tip-chip">Hello</span>
      <span className="tip-chip is-flash">{HELLO[tip.language ?? "hi"] ?? HELLO.hi}</span>
    </div>
  );
}

function DoKeyArt({ tip, t }: ArtProps) {
  const key = tip.doKey ?? "off";
  return (
    <div className="tip-stage" style={{ gap: 14 }}>
      {isCombination(key) ? (
        <HotkeyCaps hotkey={key} platform={tip.platform} />
      ) : (
        <TalkKey keyName={key} platform={tip.platform} t={t} anim="tap" />
      )}
      <Wave />
    </div>
  );
}

function ClipboardArt({ tip, hotkeys, t }: ArtProps) {
  const caps = hotkeys.clipboard ? hotkeyCaps(hotkeys.clipboard, tip.platform) : [];
  return (
    <div className="tip-stage tip-clip">
      {caps.length > 0 && (
        <span className="tip-caps">
          {caps.map((cap, i) => (
            <Key key={`${cap}-${i}`} main={cap} size="sm" wide={cap.length > 2} delay={`${0.06 * i}s`} />
          ))}
        </span>
      )}
      <div className="tip-stack">
        <span className="tip-entry is-new">
          <span className="tip-entry-icon">
            <MicGlyph />
          </span>
          <span>{t("tips.art.typed")}</span>
        </span>
        <span className="tip-entry">
          <span className="tip-entry-icon">
            <TextGlyph />
          </span>
          <span>{t("tips.art.clipOne")}</span>
        </span>
        <span className="tip-entry">
          <span className="tip-entry-icon">
            <TextGlyph />
          </span>
          <span>{t("tips.art.clipTwo")}</span>
        </span>
      </div>
    </div>
  );
}

function RecordStartArt({ tip, hotkeys, t }: ArtProps) {
  return (
    <div className="tip-stage tip-rec" style={{ flexDirection: "column", gap: 11 }}>
      <span className="tip-dock">
        <span className="tip-rec-dot" />
        <span className="tip-timer" style={{ color: "#eef0f5", margin: "0 6px 0 3px" }}>
          0:12
        </span>
        {hotkeys.pause && (
          <span className="tip-dock-btn" style={{ "--tip-delay": "2.2s" } as CSSProperties}>
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden>
              <rect x="1.5" y="1" width="2.4" height="8" rx="0.8" fill="currentColor" />
              <rect x="6.1" y="1" width="2.4" height="8" rx="0.8" fill="currentColor" />
            </svg>
          </span>
        )}
        <span className="tip-dock-btn is-stop" style={{ "--tip-delay": "0s" } as CSSProperties}>
          <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden>
            <rect x="1.2" y="1.2" width="7.6" height="7.6" rx="1.6" fill="currentColor" />
          </svg>
        </span>
      </span>
      <div className="tip-row" style={{ gap: 14 }}>
        <span className="tip-outcome">
          <HotkeyCaps hotkey={hotkeys.stop} platform={tip.platform} delay={0} />
          <span className="tip-word">{t("tips.art.stop")}</span>
        </span>
        {hotkeys.pause ? (
          <span className="tip-outcome">
            <HotkeyCaps hotkey={hotkeys.pause} platform={tip.platform} delay={2.2} />
            <span className="tip-word">{t("tips.art.pause")}</span>
          </span>
        ) : (
          <span className="tip-outcome">
            <TalkKey keyName={POINTER_KEY} platform={tip.platform} t={t} size="sm" />
            <span className="tip-word">{t("tips.art.point")}</span>
          </span>
        )}
      </div>
    </div>
  );
}

function RecordDoneArt({ t }: ArtProps) {
  return (
    <div className="tip-stage tip-done" style={{ display: "block" }}>
      <span className="tip-fly">
        <span className="tip-thumb">
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden>
            <path d="M3.5 2.2v7.6L9.8 6 3.5 2.2Z" fill="currentColor" />
          </svg>
          <span className="tip-thumb-time">0:48</span>
        </span>
      </span>
      <div className="tip-library">
        <span className="tip-library-title">{t("tips.art.library")}</span>
        <span className="tip-tiles">
          <span className="is-new" />
          <span />
          <span />
          <span />
        </span>
      </div>
      <div className="tip-chat">
        <span className="tip-bubble is-user">
          <FileChip />
        </span>
        <span className="tip-bubble is-agent">
          <span className="tip-agent-name">{t("tips.art.agent")}</span>
          {t("tips.art.agentReply")}
        </span>
      </div>
    </div>
  );
}

/** The picture for `tip`, or a soft Clipy-coloured panel for an id this build does not know. */
export function TipArt(props: ArtProps) {
  let art: ReactNode;
  switch (props.tip.id) {
    case "talkIntro":
      art = <TalkIntroArt {...props} />;
      break;
    case "talkHandsFree":
      art = hasKey(talkKeyFor(props.tip)) ? <HandsFreeArt {...props} /> : <TalkIntroArt {...props} />;
      break;
    case "talkHandsFreeStop":
      art = hasKey(talkKeyFor(props.tip)) ? <HandsFreeStopArt {...props} /> : <TalkIntroArt {...props} />;
      break;
    case "talkPoint":
      art = <PointArt {...props} />;
      break;
    case "talkPasted":
      art = <PastedArt {...props} />;
      break;
    case "dictateIntro":
      art = hasKey(props.tip.dictateKey) ? <DictateArt {...props} /> : <DictateOffArt {...props} />;
      break;
    case "dictateLearns":
      art = <LearnArt {...props} />;
      break;
    case "clipboardHistory":
      art = <ClipboardArt {...props} />;
      break;
    case "doLanguages":
      art = <LanguagesArt {...props} />;
      break;
    case "doKey":
      art = <DoKeyArt {...props} />;
      break;
    case "recordStart":
      art = <RecordStartArt {...props} />;
      break;
    case "recordDone":
      art = <RecordDoneArt {...props} />;
      break;
    default:
      art = null;
  }
  return (
    <div className="tip-art" aria-hidden>
      {art}
    </div>
  );
}
