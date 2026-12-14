import { describe, it, expect } from 'vitest';
import { applyEdges } from './edges.mts';
import { coverage } from './coverage.mts';
import { fixtureRecord } from './testing.mts';

describe('edges.json and coverage', () => {
  const req = fixtureRecord({ id: 'nym/openspec/NYM-REQ-00001', kind: 'prose', meta: { spec: 'x' } });
  const code = fixtureRecord({ id: 'nym/src/a.rs#f', kind: 'code' });
  const prop = fixtureRecord({ id: 'nym/threat-model/property/P1', kind: 'model' });

  it('merges authored edges into refs and rejects a bad relation, a missing id, and cites', () => {
    const [requirement, codeRecord, model] = [structuredClone(req), structuredClone(code), structuredClone(prop)];
    const records = [requirement, codeRecord, model];
    const errors = applyEdges([
      { from: code.id, to: req.id, rel: 'realises', at: 'e[0]' },
      { from: req.id, to: prop.id, rel: 'realises', at: 'e[1]' },
      { from: req.id, to: prop.id, rel: 'dependsOn', at: 'e[2]' },
      { from: req.id, to: 'nym/gone', rel: 'realises', at: 'e[3]' },
      { from: req.id, to: prop.id, rel: 'cites', at: 'e[4]' },
    ], records);
    expect(errors).toHaveLength(3);
    expect(requirement.refs).toEqual([{ id: prop.id, rel: 'realises' }]);
    const [line] = coverage({ requirement: [requirement], prose: [], code: [codeRecord], model: [model] });
    expect(line).toEqual({ id: req.id, spec: 'x', threatModel: [prop.id], realisedBy: [code.id] });
  });
});
