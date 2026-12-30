import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { buildDocsJsonLd } from "../../app/(docs)/seo";

const CONTENT = join(__dirname, "../../content");

const graph = (path: string[]) =>
  buildDocsJsonLd({ title: "Title" }, path)["@graph"] as Record<
    string,
    unknown
  >[];
const nodeOf = (path: string[], type: string) =>
  graph(path).find((node) => node["@type"] === type);

describe("docs structured data", () => {
  it("leaves the breadcrumb out on the docs home", () => {
    expect(nodeOf([], "BreadcrumbList")).toBeUndefined();
    expect(nodeOf([], "WebPage")).not.toHaveProperty("breadcrumb");
  });

  it("lists each path segment in the breadcrumb of an inner page", () => {
    const path = ["operators", "nodes"];
    const breadcrumb = nodeOf(path, "BreadcrumbList");
    expect(breadcrumb?.itemListElement).toHaveLength(2);
    expect(nodeOf(path, "WebPage")?.breadcrumb).toEqual({
      "@id": breadcrumb?.["@id"],
    });
  });

  // seo.ts writes no `step` or `mainEntity`, so HowTo and FAQPage would be invalid.
  it("has no page with a schemaType that seo.ts cannot complete", () => {
    const pages = readdirSync(CONTENT, { recursive: true, encoding: "utf8" })
      .filter((file) => /\.mdx?$/.test(file))
      .map((file) => ({
        file,
        type: readFileSync(join(CONTENT, file), "utf8").match(
          /^schemaType:\s*"?(\w+)"?/m,
        )?.[1],
      }));
    expect(pages.length).toBeGreaterThan(0);
    expect(
      pages.filter(({ type }) => type && type !== "TechArticle"),
    ).toEqual([]);
  });
});
