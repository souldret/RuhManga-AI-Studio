import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { BatchPage } from "../features/batch/BatchPage";
import { HistoryPage } from "../pages/HistoryPage";
import { ModelsPage } from "../pages/ModelsPage";

describe("Task 028 UI — One-Click Models, History Multi-Select & Quick Batch", () => {
  it("renders ModelsPage with one-click install button and scrollable container", () => {
    render(<ModelsPage />);
    expect(screen.getByTestId("models-page-scroll")).toBeTruthy();
    expect(screen.getByText(/Gerekli Eksik Modelleri Yükle/)).toBeTruthy();
    expect(screen.getByText(/Tüm Diller İçin Yükle/)).toBeTruthy();
  });

  it("renders HistoryPage with bulk selection controls and scrollable container", () => {
    render(<HistoryPage />);
    expect(screen.getByTestId("history-page-scroll")).toBeTruthy();
    expect(screen.getByText(/Filtrelenenleri Seç/)).toBeTruthy();
    expect(screen.getByText(/Başarısızları Seç/)).toBeTruthy();
  });

  it("renders BatchPage with Quick Batch Translation card without mandatory series creation", () => {
    render(<BatchPage />);
    expect(screen.getByTestId("quick-batch-card")).toBeTruthy();
    expect(screen.getByText("Hızlı Toplu Çeviri")).toBeTruthy();
    expect(screen.getByText(/Tümünü Çevir/)).toBeTruthy();
  });
});
