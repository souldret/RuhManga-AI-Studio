import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ShutdownModal } from "../../../components/ShutdownModal";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import { defaultBatchConfig } from "../../../types/batch";
import { BatchPage } from "../BatchPage";
import { BatchConfigPanel } from "../panels/BatchConfigPanel";
import { useBatchStore } from "../stores/useBatchStore";

afterEach(() => {
  cleanup();
  useBatchStore.setState({
    batches: [],
    interruptedBatches: [],
    selectedBatchId: null,
    selectedBatch: null,
    wizardOpen: false,
    exportModalOpen: false,
    runningBatchId: null,
  });
  useDesktopStore.setState({ shutdownPromptOpen: false, activeJobId: null });
});

describe("Batch UI (Task 015)", () => {
  it("renders empty batch queue state with Turkish import CTA", () => {
    render(<BatchPage />);
    expect(screen.getByText("Toplu İşlemler")).toBeTruthy();
    expect(screen.getByText(/İçe Aktar \/ Kuyruğa Ekle/)).toBeTruthy();
    expect(screen.getByText(/Çoklu Bölüm ve Arşiv Çeviri Kuyruğu Hazır/)).toBeTruthy();
  });

  it("renders interrupted recovery banner when interrupted batches exist", () => {
    const cfg = defaultBatchConfig();
    useBatchStore.setState({
      interruptedBatches: [
        {
          batch_id: "batch-int-1",
          name: "Kesintiye Uğrayan Seri",
          series_id: null,
          source_import_id: null,
          status: "interrupted",
          pipeline_config_json: "{}",
          config: cfg,
          hardware_profile: "auto",
          quality_preset: "balanced",
          priority: "normal",
          explicit_order: 1,
          pause_requested: false,
          cancel_requested: false,
          current_chapter_id: null,
          current_page_id: null,
          current_stage: null,
          memory_snapshot_ref: null,
          memory_snapshot_ids: [],
          created_unix_ms: 1,
          updated_unix_ms: 1,
          started_unix_ms: null,
          completed_unix_ms: null,
          last_error: null,
        },
      ],
    });
    render(<BatchPage />);
    expect(screen.getByText(/Yarım kalan işlemler bulundu/)).toBeTruthy();
  });

  it("renders BatchConfigPanel with Turkish quality and failure options", () => {
    render(
      <BatchConfigPanel
        batchId="batch-1"
        config={defaultBatchConfig()}
        onSave={async () => undefined}
      />
    );
    expect(screen.getByText("Toplu İşlem Ayarları")).toBeTruthy();
    expect(screen.getByText("Seri Hafızası & Onaylı Sözlük")).toBeTruthy();
  });

  it("renders 3-option Turkish ShutdownModal when active batch is running", () => {
    useBatchStore.setState({ runningBatchId: "batch-active-1" });
    useDesktopStore.setState({ shutdownPromptOpen: true });
    render(<ShutdownModal />);
    expect(screen.getByText("Uygulamaya Dön")).toBeTruthy();
    expect(screen.getByText("Kuyruğu Duraklat ve Kapat")).toBeTruthy();
    expect(screen.getByText("İşlemleri İptal Et ve Kapat")).toBeTruthy();
  });
});
