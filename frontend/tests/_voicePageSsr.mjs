import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

export async function voicePageRenderer(server) {
  const { VoiceBuiltinStore } = await server.ssrLoadModule("/src/features/voice/VoiceRuntimeProvider.jsx");
  return (Page, status, props = {}) => {
    const builtin = { status, busy: "", act() {} };
    const value = { read: () => builtin, subscribe: () => () => {} };
    return renderToStaticMarkup(React.createElement(VoiceBuiltinStore.Provider, { value },
      React.createElement(Page, props)));
  };
}
