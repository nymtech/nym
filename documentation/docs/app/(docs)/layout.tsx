import type { ReactNode } from "react";
import Link from "next/link";
import { Footer, Layout, Navbar } from "nextra-theme-docs";
import { Banner } from "nextra/components";
import { getPageMap } from "nextra/page-map";
import { Explorer } from "components/explorer-link";
import { Matrix } from "components/matrix-link";

// Docs chrome for the content routes. Mounts the nextra-theme-docs <Layout> with the page
// map, banner, navbar (plus the Explorer/Matrix links) and footer. editLink/feedback are
// disabled to match the old theme.config.tsx. The route group keeps URLs unchanged.

// guides for the changes operators have to deploy, shown in the banner
const bannerGuides = [
  { href: "/operators/nodes/maintenance/server-upgrade#steps-to-upgrade-gateway-tls", label: "Post-quantum TLS" },
  { href: "/operators/nodes/maintenance/server-upgrade#steps-to-upgrade-your-server", label: "OS upgrade" },
  { href: "/operators/nodes/maintenance/server-upgrade#steps-to-get-an-ip-certificate", label: "IP certificates" },
  { href: "/operators/nodes/nym-node/configuration#quic-transport-bridge-deployment", label: "Bridges" },
];

const banner = (
  <Banner storageKey="node-upgrades-2026-12">
    <span>
      Important changes for Nym nodes and their servers. Deploy them with these guides:{" "}
      {bannerGuides.map((guide, i) => (
        <span key={guide.href}>
          {i > 0 && ", "}
          <Link href={guide.href} style={{ textDecoration: "underline" }}>
            {guide.label}
          </Link>
        </span>
      ))}
      .
    </span>
  </Banner>
);

const navbar = (
  <Navbar
    logo={
      <span
        style={{ fontFamily: "var(--font-mono)", fontSize: "1.1rem", fontWeight: 700 }}
      >
        Nym Docs
      </span>
    }
    projectLink="https://github.com/nymtech/nym"
  >
    <Explorer />
    <Matrix />
  </Navbar>
);

const footer = (
  <Footer>
    <span>
      © {new Date().getFullYear()} Nym Technologies SA ·{" "}
      <Link href="/about/how-these-docs-are-checked">How these docs are checked</Link>
    </span>
  </Footer>
);

export default async function DocsLayout({ children }: { children: ReactNode }) {
  return (
    <Layout
      banner={banner}
      navbar={navbar}
      footer={footer}
      pageMap={await getPageMap()}
      docsRepositoryBase="https://github.com/nymtech/nym/tree/develop/documentation/docs"
      darkMode
      nextThemes={{ defaultTheme: "dark" }}
      sidebar={{ defaultMenuCollapseLevel: 1, autoCollapse: true }}
      // PageActions has its own "Copy page" (the generated .md); the theme's would be a second one.
      copyPageButton={false}
      editLink={null}
      feedback={{ content: null }}
    >
      {children}
    </Layout>
  );
}
