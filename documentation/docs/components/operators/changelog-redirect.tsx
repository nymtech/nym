"use client";

// Old links to an entry of the changelog (`/operators/changelog#<anchor>`) go to the
// page that has the entry now. The browser does not send the anchor to the server, so
// a redirect in next.config.js cannot do this. changelog-anchors.json lists the
// anchors of each page, and a test checks that they exist.
import { useEffect } from "react";
import { useRouter } from "next/navigation";

export const ChangelogRedirect = () => {
  const router = useRouter();

  useEffect(() => {
    const forward = async () => {
      const { hash } = window.location;
      // Nextra strips dots from anchors, but links with them are around (#v2026.17-djibouti)
      const anchor = hash.slice(1).replaceAll(".", "");
      if (!anchor || document.getElementById(anchor)) return;
      const { default: pages } = await import("./changelog-anchors.json");
      const page = Object.entries(pages).find(([, anchors]) => anchors.includes(anchor));
      // The reader can click another link while the list loads
      if (page && window.location.hash === hash) router.replace(`${page[0]}#${anchor}`);
    };
    forward();
    window.addEventListener("hashchange", forward);
    return () => window.removeEventListener("hashchange", forward);
  }, [router]);

  return null;
};
