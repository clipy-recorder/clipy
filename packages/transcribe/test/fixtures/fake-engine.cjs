/**
 * Fake CommonJS sherpa-onnx engine for crash-recovery tests.
 * Configured via CLIPY_FAKE_ENGINE_CONFIG and persists cross-restart state
 * to CLIPY_FAKE_ENGINE_STATE (plus an optional marker file for single crashes).
 */
const { existsSync, readFileSync, writeFileSync } = require("node:fs");

function readJson(path, fallback) {
  if (!path || !existsSync(path)) return fallback;
  return JSON.parse(readFileSync(path, "utf8"));
}

function writeJson(path, data) {
  if (!path) return;
  writeFileSync(path, JSON.stringify(data, null, 2));
}

function getConfig() {
  return readJson(process.env.CLIPY_FAKE_ENGINE_CONFIG, {});
}

function updateState(mutate) {
  const statePath = process.env.CLIPY_FAKE_ENGINE_STATE;
  const state = readJson(statePath, {
    loadCalls: 0,
    decodeCalls: 0,
    sampleRates: [],
  });
  mutate(state);
  writeJson(statePath, state);
  return state;
}

module.exports = {
  OfflineRecognizer: {
    async createAsync(_recognizerConfig) {
      const config = getConfig();
      updateState((s) => {
        s.loadCalls += 1;
      });

      if (config.mode === "load-throw") {
        throw new Error(config.errorMessage || "corrupt onnx model");
      }

      if (config.mode === "load-exit") {
        process.exit(1);
      }

      return {
        createStream() {
          const stream = { sampleRate: 0 };
          stream.acceptWaveform = ({ sampleRate }) => {
            stream.sampleRate = sampleRate;
          };
          return stream;
        },
        async decodeAsync(stream) {
          const cfg = getConfig();
          const state = updateState((s) => {
            s.decodeCalls += 1;
            s.sampleRates.push(stream.sampleRate);
          });
          const callIndex = state.decodeCalls;

          if (cfg.mode === "crash-all") {
            process.exit(1);
          }

          if (
            cfg.mode === "crash-once" &&
            callIndex === cfg.crashAtDecode &&
            cfg.crashMarkerFile &&
            !existsSync(cfg.crashMarkerFile)
          ) {
            writeFileSync(cfg.crashMarkerFile, String(callIndex));
            process.exit(1);
          }

          const resp = cfg.responses && cfg.responses[String(callIndex)];
          if (resp) return resp;
          return {
            text: `piece ${callIndex}`,
            tokens: [],
            timestamps: [],
          };
        },
      };
    },
  },
};
