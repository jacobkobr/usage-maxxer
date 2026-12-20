import { useState } from "react";
import { PageTitle, Segmented } from "../components/ui";
import { WorkHours } from "./schedule/WorkHours";
import { TimelineView } from "./schedule/TimelineView";
import { Tasks } from "./schedule/Tasks";
import { Recommendations } from "./schedule/Recommendations";

type Tab = "hours" | "timeline" | "tasks" | "recommendations";

export function Schedule() {
  const [tab, setTab] = useState<Tab>("hours");
  return (
    <>
      <PageTitle
        title="Schedule"
        description="Working hours, recurring tasks, and how usage windows line up with your day."
        actions={
          <Segmented<Tab>
            label="Schedule view"
            value={tab}
            onChange={setTab}
            options={[
              { value: "hours", label: "Work hours" },
              { value: "timeline", label: "Timeline" },
              { value: "tasks", label: "Tasks" },
              { value: "recommendations", label: "Recommendations" },
            ]}
          />
        }
      />
      {tab === "hours" && <WorkHours />}
      {tab === "timeline" && <TimelineView />}
      {tab === "tasks" && <Tasks />}
      {tab === "recommendations" && <Recommendations />}
    </>
  );
}
