import { createContext } from "react";

/** 当前页面路径。弹窗和抽屉挂在 body 上、画板切页不卸载，要靠它知道用户已经离开原来的页面。 */
export const HostPageContext = createContext("");
