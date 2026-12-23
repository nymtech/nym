import specifications from "./specifications/_meta.js";
import threatModel from "./threat-model/_meta.js";
import nymvpn from "./nymvpn/_meta.js";
import network from "./network/_meta.js";
import developers from "./developers/_meta.js";
import operators from "./operators/_meta.js";
import apis from "./apis/_meta.js";
import about from "./about/_meta.js";

// Each top-bar entry opens a dropdown of its section's pages. The items come from
// the section's own _meta, so the dropdown and the sidebar keep the same titles,
// apart from the group prefix.
// A menu item must name a page or an href, so separators are left out; a titled
// separator becomes a prefix on the items of its group ("Rust: nym-sdk"), up to
// the next separator.
const menu = (title, meta) => {
  let group = "";
  const items = Object.entries(meta).flatMap(([key, value]) => {
    if (typeof value === "string") return [[key, { title: group + value }]];
    if (value.type === "separator") {
      group = value.title ? `${value.title}: ` : "";
      return [];
    }
    if (value.display === "hidden" || !value.title) return [];
    const item = { title: group + value.title };
    return [[key, value.href ? { ...item, href: value.href } : item]];
  });
  return { title, type: "menu", items: Object.fromEntries(items) };
};

export default {
  index: {
    display: "hidden",
    theme: {
      layout: "full",
      sidebar: false,
      toc: false,
      breadcrumb: false,
      pagination: false,
      timestamp: false,
    },
  },
  specifications: menu("Specs", specifications),
  "threat-model": menu("Threat Model", threatModel),
  nymvpn: menu("NymVPN", nymvpn),
  network: menu("Network", network),
  developers: menu("Developers", developers),
  operators: menu("Operators", operators),
  apis: menu("APIs", apis),
  about: menu("About", about),
};
