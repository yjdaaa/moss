import React, { useRef, useState } from "react";
import { Picker, Row } from "../../../ui/index.js";

/** 选项多、放不进分段控件时用的一行：右边写当前选的，点开小窗再选。 */
export function PickRow({ id, title, subtitle = null, value, options, onSelect, disabled = false }) {
  const [open, setOpen] = useState(false);
  const rowRef = useRef(null);
  return (
    <>
      <Row
        ref={rowRef}
        id={id}
        data-value={value}
        title={title}
        subtitle={subtitle}
        disabled={disabled}
        chevron
        value={options.find((opt) => opt.value === value)?.label}
        aria-haspopup="listbox"
        onClick={() => setOpen(true)}
      />
      <Picker
        open={open}
        onClose={() => setOpen(false)}
        anchorRef={rowRef}
        title={title}
        options={options}
        value={value}
        onSelect={onSelect}
        data-testid={`${id}-picker`}
      />
    </>
  );
}
