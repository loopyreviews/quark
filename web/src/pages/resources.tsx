// The services, pipelines, images, secrets, volumes, controls and integrations pages, routed from
// one place so app.tsx only needs two lines for all of them.
import type { ReactNode } from "react";
import type { Route } from "../router.ts";
import type { NavKey } from "../shell/Shell.tsx";
import { Controls } from "./controls/Controls.tsx";
import { NewControl } from "./controls/NewControl.tsx";
import { Images } from "./images/Images.tsx";
import { RepositoryPage } from "./images/Repository.tsx";
import { IntegrationPage } from "./integrations/Integration.tsx";
import { Integrations } from "./integrations/Integrations.tsx";
import { NewIntegration } from "./integrations/NewIntegration.tsx";
import { ApplyManifest } from "./pipelines/Apply.tsx";
import { PipelinePage } from "./pipelines/Pipeline.tsx";
import { Pipelines } from "./pipelines/Pipelines.tsx";
import { Secrets } from "./secrets/Secrets.tsx";
import { NewService } from "./services/NewService.tsx";
import { ServicePage } from "./services/Service.tsx";
import { Services } from "./services/Services.tsx";
import { Volumes } from "./volumes/Volumes.tsx";

/** The navigation entry a route belongs to, or null when it isn't one of these pages. */
export function resourceKey(r: Route): NavKey | null {
  switch (r.name) {
    case "services":
    case "service-new":
    case "service":
      return "services";
    case "pipelines":
    case "pipeline-apply":
    case "pipeline":
      return "pipelines";
    case "images":
    case "repository":
      return "images";
    case "secrets":
      return "secrets";
    case "volumes":
      return "volumes";
    case "controls":
    case "control-new":
      return "controls";
    case "integrations":
    case "integration-new":
    case "integration":
      return "integrations";
    default:
      return null;
  }
}

export function resourcePage(r: Route): ReactNode | null {
  switch (r.name) {
    case "services":
      return <Services />;
    case "service-new":
      return <NewService />;
    case "service":
      return <ServicePage key={r.id} id={r.id} />;
    case "pipelines":
      return <Pipelines />;
    case "pipeline-apply":
      return <ApplyManifest />;
    case "pipeline":
      return <PipelinePage key={r.pipeline} name={r.pipeline} />;
    case "images":
      return <Images />;
    case "repository":
      return <RepositoryPage key={r.repo} repo={r.repo} />;
    case "secrets":
      return <Secrets />;
    case "volumes":
      return <Volumes />;
    case "controls":
      return <Controls />;
    case "control-new":
      return <NewControl />;
    case "integrations":
      return <Integrations />;
    case "integration-new":
      return <NewIntegration />;
    case "integration":
      return <IntegrationPage key={r.id} id={r.id} />;
    default:
      return null;
  }
}
