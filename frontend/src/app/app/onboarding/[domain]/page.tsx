"use client";

import { use, useState } from "react";
import { ArrowRight, RefreshCw } from "lucide-react";
import useSWR from "swr";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { CompanyProfile, RerunModal } from "@/components/app/work/company-profile";
import { RunProgress } from "@/components/app/work/run-progress";
import { SetupChecklist } from "@/components/app/work/setup-checklist";
import { ListSkeleton, LoadError, MicroLabel, toastError } from "@/components/app/work/states";
import { SegmentIcon } from "@/components/app/work/status";
import { Button, LinkButton } from "@/components/ui/button";
import { Card, EmptyState, Skeleton } from "@/components/ui/misc";
import type { ProjectDetail, ProjectSummary, SegmentWithStats } from "@/lib/types";
import { compact } from "@/lib/utils";
import { fetcher } from "@/hooks/use-me";
import { api } from "@/lib/api";

// The slug is the domain, or `p-<project id>` for projects without a website (same convention as the public demo).
export default function OnboardingRunPage({ params }: PageProps<"/app/onboarding/[domain]">) {
  const { domain } = use(params);
  const slug = decodeURIComponent(domain);
  const byId = slug.startsWith("p-") ? slug.slice(2) : null;
  const [rerunning, setRerunning] = useState(false);
  const [continuing, setContinuing] = useState(false);

  const { data: projects, error: listError, mutate: retryList } = useSWR<ProjectSummary[]>(byId ? null : "/projects", fetcher);
  const projectId =
    byId ??
    projects
      ?.filter((p) => p.domain === slug)
      .sort((a, b) => b.created_at.localeCompare(a.created_at))[0]?.id;

  const { data: detail, error, mutate } = useSWR<ProjectDetail>(projectId ? `/projects/${projectId}` : null, fetcher);

  if (listError) return <LoadError error={listError} retry={() => retryList()} page className="min-h-[60vh]" />;
  if (error) return <LoadError error={error} retry={() => mutate()} page className="min-h-[60vh]" />;
  if (projects && !projectId) {
    return (
      <EmptyState
        page
        className="min-h-[60vh]"
        title="Project not found"
        action={
          <LinkButton href="/app/onboarding" variant="outline">
            Create a project
          </LinkButton>
        }
      >
        There is no project for {slug} in this organization.
      </EmptyState>
    );
  }
  if (!detail) {
    return (
      <PageBody className="grid gap-4 pt-10 xl:grid-cols-[minmax(0,1fr)_360px]">
        <Skeleton className="h-96 rounded-2xl" />
        <Skeleton className="h-64 rounded-2xl" />
      </PageBody>
    );
  }

  const { project, settings, latest_run: run } = detail;
  // A run that stopped after step 1 leaves the project `ready` so research can be re-run, but onboarding isn't done.
  const failed = project.status === "failed" || run?.status === "failed" || run?.status === "cancelled";
  const done = !failed && project.status !== "researching";
  // Before step 2 there's nothing to keep, so continuing would be the same as running it again.
  const canContinue = failed && !!run && run.step > 1;

  const resume = async () => {
    setContinuing(true);
    try {
      await api(`/projects/${project.id}/research`, { body: { resume: true } });
      await mutate();
    } catch (e) {
      toastError(e);
    } finally {
      setContinuing(false);
    }
  };

  return (
    <>
      <PageHeader
        title={
          failed
            ? "Research didn't finish"
            : done
              ? `${project.name || project.domain} is ready`
              : `Setting up ${project.domain ?? "your project"}`
        }
        description={
          failed
            ? canContinue
              ? "Continue where it stopped, or run it again from the start and tell the agent what it got wrong."
              : "Run it again. You can tell the agent what it got wrong."
            : done
              ? "Review the campaigns, connect a mailbox and start sending."
              : "Splee is researching your company and market. You can leave this page, the agent keeps working."
        }
        actions={
          <>
            {/* Up here because on a phone the company profile's own Re-run button is below the fold. */}
            {canContinue && (
              <Button onClick={resume} loading={continuing}>
                Continue
              </Button>
            )}
            {failed && (
              <Button variant={canContinue ? "outline" : "primary"} onClick={() => setRerunning(true)}>
                <RefreshCw className="size-4" /> Re-run research
              </Button>
            )}
            <LinkButton href={`/app/p/${project.id}`} variant={done ? "primary" : "outline"}>
              Project overview <ArrowRight className="size-4" />
            </LinkButton>
          </>
        }
      />
      <RerunModal projectId={project.id} open={rerunning} onClose={() => setRerunning(false)} />
      {/* Side by side only from xl. At lg the sidebar leaves 720px, so the run log and campaigns got less room than the profile. */}
      <PageBody className="grid grid-cols-[minmax(0,1fr)] items-start gap-4 xl:grid-cols-[minmax(0,1fr)_360px]">
        <div className="flex flex-col gap-4">
          {run && <RunProgress key={run.id} run={run} />}
          <Campaigns projectId={project.id} />
        </div>
        <div className="flex flex-col gap-4">
          {done && <SetupChecklist projectId={project.id} settings={settings} />}
          <CompanyProfile project={project} />
        </div>
      </PageBody>
    </>
  );
}

function Campaigns({ projectId }: { projectId: string }) {
  const { data: segments, error, mutate } = useSWR<SegmentWithStats[]>(`/projects/${projectId}/segments`, fetcher);
  if (error) return <LoadError error={error} retry={() => mutate()} />;
  if (!segments) return <ListSkeleton rows={3} />;
  if (segments.length === 0) return null;
  return (
    <Card className="p-5">
      <MicroLabel className="mb-3">Campaigns {segments.length}</MicroLabel>
      <ul className="flex flex-col gap-2">
        {segments.map((s) => (
          <li key={s.id} className="flex items-center gap-3 rounded-xl border border-border px-3 py-2">
            <SegmentIcon name={s.icon} />
            <div className="min-w-0 flex-1">
              <p className="truncate text-sm font-medium">{s.name}</p>
              <p className="truncate text-xs text-muted-foreground">{s.description}</p>
            </div>
            <span className="text-sm tabular-nums">{compact(s.est_size)}</span>
          </li>
        ))}
      </ul>
    </Card>
  );
}
