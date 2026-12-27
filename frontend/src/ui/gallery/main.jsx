import React from "react";
import { createRoot } from "react-dom/client";
import "../../styles.css";
import "../index.css";
import "./gallery.css";
import { installPhoneLayout } from "../../shared/lib/phoneLayout.js";
import { AppDialogHost } from "../../components/AppDialog.jsx";
import { DialogEstop } from "../../components/DialogEstop.jsx";
import { GalleryApp } from "./GalleryApp.jsx";

if (!import.meta.env.DEV) {
  throw new Error("MOSS UI 样张页仅可在开发服务器下打开");
}

installPhoneLayout();

createRoot(document.getElementById("root")).render(
  <React.StrictMode>
    <GalleryApp />
    <AppDialogHost />
    <DialogEstop />
  </React.StrictMode>,
);
