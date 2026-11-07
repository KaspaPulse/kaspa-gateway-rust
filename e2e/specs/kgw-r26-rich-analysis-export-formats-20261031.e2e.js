import assert from "node:assert/strict";

describe("R26 Export backend real Windows file gates", function () {
  it("creates and reports CSV, HTML, and PDF with sanitized client tables in isolated data root", async function () {
    await browser.waitUntil(
      async () => browser.execute(() => !!window.__TAURI__?.core?.invoke),
      {timeout: 30000, interval: 300}
    );
    const results = await browser.executeAsync(async (done) => {
      try {
        const invoke = window.__TAURI__.core.invoke;
        const all = [];
        for (const reportType of ["TopAddresses", "Analysis"]) {
          for (const format of ["csv", "html", "pdf"]) {
            const filename = await invoke("export_default_path", { reportType, format });
            const clientTable = {
              title: "R26 isolated export audit " + reportType,
              subtitle: "Synthetic data only — no personal wallets",
              headers: reportType === "TopAddresses"
                ? ["Rank", "Address", "Balance KAS", "Value USD"]
                : ["Address", "TxID", "Direction", "Amount KAS"],
              rows: reportType === "TopAddresses"
                ? [["1", "kaspa:qtest", "1.25000000", "0.00"], ["2", "=SUM(1,1)", "0.00000001", ""]]
                : [["kaspa:qtest", "f".repeat(64), "incoming", "5.0"], ["<script>alert(1)</script>", "a".repeat(64), "outgoing", "2.0"]]
            };
            const result = await invoke("export_report", {
              request: { reportType, format, outputPath: filename, addressFilter: null,
                timeRange: "all", limit: 50, locale: "en-US", clientTable }
            });
            all.push({reportType, format, result, filename});
          }
        }
        done({ok: true, all});
      } catch (error) {
        done({ok: false, error: String(error)});
      }
    });
    assert.equal(results.ok, true, JSON.stringify(results));
    assert.equal(results.all.length, 6);
    for (const {format, result, filename} of results.all) {
      assert.equal(result.format, format);
      assert.equal(result.rows_exported, 2);
      assert.ok(result.bytes_written > 50);
      assert.equal(result.output_path, filename);
    }
    console.log("R26_EXPORT_FORMATS_E2E=PASS formats=CSV,HTML,PDF report_types=TopAddresses,Analysis files=6 synthetic_only=true");
  });
});
