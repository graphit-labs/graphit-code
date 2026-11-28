import { useEffect, useState } from 'react';
import { projectVersionsApi, type ProjectVersionsResponse } from '@/api/projectVersions';
import { describeVersion } from '@/lib/projectVersion';
import { useAppStore } from '@/store/appStore';
import { ContextSelect } from './ContextSelect';

/**
 * The project version selector of the working context. A version is a Git branch; every
 * store of the active project is read and written in the selected one. "" in the store means
 * the version checked out in the selected directory.
 */
export function VersionSelect({ refreshTick }: { refreshTick: number }) {
  const { activeProjectDir, activeProjectVersion, projectsLoaded, setProjectVersion } = useAppStore();
  const hasProject = projectsLoaded && Boolean(activeProjectDir);
  const requestKey = hasProject ? `${activeProjectDir}|${refreshTick}` : '';
  const [result, setResult] = useState<{ key: string; response: ProjectVersionsResponse | null; error: string }>({ key: '', response: null, error: '' });

  useEffect(() => {
    if (!requestKey) return;
    let current = true;
    projectVersionsApi.list({ projectDir: activeProjectDir })
      .then(response => { if (current) setResult({ key: requestKey, response, error: '' }); })
      .catch((e: Error) => { if (current) setResult({ key: requestKey, response: null, error: e.message || 'Versions are unavailable.' }); });
    return () => { current = false; };
  }, [requestKey, activeProjectDir]);

  const settled = result.key === requestKey;
  const loading = Boolean(requestKey) && !settled;
  const response = settled ? result.response : null;
  const error = settled ? result.error : '';
  const versions = response?.versions ?? [];
  const checkoutVersion = response?.current ?? '';
  const selected = activeProjectVersion || checkoutVersion;
  const options = versions.map(version => ({
    value: version.name,
    label: version.name,
    detail: describeVersion(version, response ?? { remote: false, git: false }),
    group: version.checkouts?.length ? 'checkouts' : 'others',
  }));
  if (selected && !versions.some(version => version.name === selected)) {
    options.push({ value: selected, label: selected, detail: 'No Graphit data yet.', group: 'others' });
  }
  const selectedOption = options.find(option => option.value === selected);

  let display: string;
  if (!hasProject) display = projectsLoaded ? 'Select a project' : 'Loading…';
  else if (loading && !response) display = 'Loading versions…';
  else if (error) display = selected || 'Unavailable';
  else display = selectedOption?.label || selected || 'No versions';

  const choose = (choice: string) => {
    const version = choice === checkoutVersion ? '' : choice;
    if (version !== activeProjectVersion) setProjectVersion(version);
  };

  return <ContextSelect label="Version" value={selected} display={display}
    title={error ? `Versions could not be listed: ${error}` : selectedOption?.detail}
    groups={[['checkouts', 'Checked out'], ['others', 'Other versions with data']]}
    options={options}
    disabled={!hasProject || (loading && !response) || (!options.length && !error)}
    onChange={choose} />;
}
