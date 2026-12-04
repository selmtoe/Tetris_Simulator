"""Compare saved browser intermediates and placements with native fixtures.

All mismatches are retained. Scores and OCR metadata are reported separately;
they are never silently treated as an exact native match.
"""
from pathlib import Path
import argparse, json

def load(path): return json.loads(Path(path).read_text(encoding='utf-8-sig'))

def compare(native, browser):
    report = {'exactAutosave': native == browser, 'sides': {}}
    fields = ['startTime', 'time', 'piece', 'action', 'hold', 'next', 'garbage',
              'placement', 'score', 'flags', 'observedBoard', 'recoveredBoard', 'fullBoard']
    for player in ['p1', 'p2']:
        a, b = native['labels'][player], browser['labels'][player]
        mismatches = {field: [i for i, (x, y) in enumerate(zip(a, b)) if x[column] != y[column]]
                      for column, field in enumerate(fields)}
        missing = list(range(min(len(a), len(b)), max(len(a), len(b))))
        structural = ['startTime', 'time', 'piece', 'action', 'hold', 'next', 'garbage', 'placement',
                      'flags', 'observedBoard', 'recoveredBoard', 'fullBoard']
        physical = ['startTime', 'time', 'piece', 'action', 'hold', 'next', 'garbage',
                    'placement', 'recoveredBoard', 'fullBoard']
        report['sides'][player] = {
            'nativePhases': len(a), 'browserPhases': len(b), 'missingOrExtraPhases': missing,
            'mismatchPhases': mismatches,
            'behaviorAndObservedBoardsIdentical': not missing and not any(mismatches[f] for f in structural),
            'physicalReconstructionIdentical': not missing and not any(mismatches[f] for f in physical),
            'flagsOtherThanOrderConfirmationIdentical': not missing and all(
                (x[9] & ~4) == (y[9] & ~4) for x, y in zip(a, b)),
            'maximumAbsoluteScoreDifference': max((abs(x[8] - y[8]) for x, y in zip(a, b)), default=0),
            'nativeUnresolved': sum(bool(x[9] & 8) for x in a),
            'browserUnresolved': sum(bool(x[9] & 8) for x in b),
            'queueObservationsIdentical': native['queueObservations'][player] == browser['queueObservations'][player],
            'originalQueueObservationsIdentical': native.get('originalQueueObservations', {}).get(player)
                == browser.get('originalQueueObservations', {}).get(player)}
    report['trajectoryRepairIdentical'] = native['trajectoryRepair'] == browser['trajectoryRepair']
    report['schemaReviewAndCountsIdentical'] = native.get('schema') == browser.get('schema') and \
        native.get('review') == browser.get('review') and \
        native.get('integrity', {}).get('counts') == browser.get('integrity', {}).get('counts')
    report['playerNamesIdentical'] = native['playerNames'] == browser['playerNames']
    report['playerNameTextAndStatusIdentical'] = all(
        all(native['playerNames'][side].get(field) == browser['playerNames'][side].get(field)
            for field in ['text', 'attempted', 'engine', 'error', 'crop']) for side in ['p1', 'p2'])
    report['maximumNameConfidenceDifference'] = max(
        abs(native['playerNames'][side].get('confidence', 0) - browser['playerNames'][side].get('confidence', 0))
        for side in ['p1', 'p2'])
    report['sessionIdentical'] = native['session'] == browser['session']
    report['behaviorGatePassed'] = all(side['behaviorAndObservedBoardsIdentical'] and
        side['queueObservationsIdentical'] and side['originalQueueObservationsIdentical']
        for side in report['sides'].values()) and report['trajectoryRepairIdentical'] and report['sessionIdentical']
    report['exactNumericalAndMetadataGatePassed'] = report['behaviorGatePassed'] and report['playerNamesIdentical'] and all(
        not side['mismatchPhases']['score'] for side in report['sides'].values())
    # This is a separate observable-outcome check, never a replacement for
    # the strict intermediate checks above. Changed observations/confirmation
    # flags still require an explanation and review before adoption.
    report['physicalOutcomeGatePassed'] = all(side['physicalReconstructionIdentical'] and
        side['flagsOtherThanOrderConfirmationIdentical'] and side['queueObservationsIdentical'] and
        side['originalQueueObservationsIdentical'] for side in report['sides'].values()) and \
        report['trajectoryRepairIdentical'] and report['sessionIdentical'] and report['playerNameTextAndStatusIdentical'] and \
        report['schemaReviewAndCountsIdentical']
    return report

if __name__ == '__main__':
    parser = argparse.ArgumentParser(); parser.add_argument('native'); parser.add_argument('browser'); parser.add_argument('output')
    args = parser.parse_args(); data = load(args.browser)
    result = compare(load(args.native), data['results'][0]['autosave'])
    Path(args.output).write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding='utf-8')
    print(json.dumps({key: value for key, value in result.items() if key != 'sides'}))
