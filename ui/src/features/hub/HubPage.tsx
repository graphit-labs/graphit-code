import { useEffect } from 'react'
import { Link, useLocation, useParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { useHubProvider } from '@/api/hub'
import { Page, PageHeader } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Catalogue } from './Catalogue'
import { Installed } from './Installed'
import { Share } from './Share'
import { scrollMainToTop } from './lib'

const SECTIONS = ['catalog', 'installed', 'publish'] as const
type Section = (typeof SECTIONS)[number]

/**
 * Hub (Broker accounts only): find what others share and read it in place, install it for your
 * agents, see and maintain what is installed, and share this project's own artifacts.
 */
export function HubPage() {
  const { t } = useTranslation()
  const { section } = useParams()
  const { search } = useLocation()
  const provider = useHubProvider()
  const tab: Section = SECTIONS.includes(section as Section) ? (section as Section) : 'catalog'
  useEffect(scrollMainToTop, [tab])
  return (
    <Page wide>
      <PageHeader title={t('hub.title')} description={t('hub.description')} meta={provider && <Badge tone="outline">{t('hub.provider', { provider })}</Badge>} />
      <Tabs value={tab}>
        <TabsList aria-label={t('hub.sections')} className="mb-4 max-w-full overflow-x-auto">
          {SECTIONS.map((s) => (
            <TabsTrigger key={s} value={s} asChild>
              {/* The catalogue keeps its search when coming back to it. */}
              <Link to={`/hub/${s}${s === tab ? search : ''}`}>{t(`hub.tabs.${s}`)}</Link>
            </TabsTrigger>
          ))}
        </TabsList>
        <TabsContent value="catalog">
          <Catalogue />
        </TabsContent>
        <TabsContent value="installed">
          <Installed />
        </TabsContent>
        <TabsContent value="publish">
          <Share />
        </TabsContent>
      </Tabs>
    </Page>
  )
}
