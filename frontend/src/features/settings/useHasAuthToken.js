import { useEffect, useState } from "react";
import { readAuthToken } from "../../api/client.js";

/** 是否已完成局域网配对（侧栏与手机顶栏的配对入口共用）。 */
export function useHasAuthToken() {
  const [hasToken, setHasToken] = useState(Boolean(readAuthToken()));
  useEffect(() => {
    const refresh = () => setHasToken(Boolean(readAuthToken()));
    window.addEventListener("laser-auth-required", refresh);
    window.addEventListener("laser-auth-changed", refresh);
    return () => {
      window.removeEventListener("laser-auth-required", refresh);
      window.removeEventListener("laser-auth-changed", refresh);
    };
  }, []);
  return hasToken;
}
