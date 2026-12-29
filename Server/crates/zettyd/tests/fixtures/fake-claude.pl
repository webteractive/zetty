#!/usr/bin/perl
# A fake Claude for the hibernate handoff tests: draws its prompt box and,
# asked to /compact, acts by FAKE_MODE: `compacts` (default) writes the
# compaction marker to its transcript, `draft` keeps a draft in its box,
# `busy` shows a compaction running and never finishes. Asked to write a
# handoff brief, it writes one, unless FAKE_MODE is `nobrief`. Each start's
# arguments go to $HOME/claude-starts.log, what it was asked to /compact
# to $HOME/fake-claude-typed-$FAKE_SESSION, every byte it reads to
# $HOME/fake-claude-keys-$FAKE_SESSION.
use utf8;
binmode(STDOUT, ':utf8');
$| = 1;
my $mode = $ENV{FAKE_MODE} // 'compacts';
if (open(my $starts, '>>', "$ENV{HOME}/claude-starts.log")) { print $starts "@ARGV\n"; close $starts; }
my $t = "$ENV{HOME}/.claude/projects/-tmp/$ENV{FAKE_SESSION}.jsonl";
system('stty raw -echo');
# Ended (a relaunch's quit), it gives the terminal back as Claude does: a
# shell that does not reset modes itself (dash) would read no Enter.
$SIG{TERM} = sub { system('stty sane'); exit 0 };
my $rule = "─" x 24;
my $busy = 0;
sub draw {
  my $in = $mode eq 'draft' ? 'half typed' : '';
  print "\r\n✳ Compacting conversation… (3s)" if $busy;
  print "\r\n$rule\r\n❯ $in\r\n$rule\r\n";
}
draw();
my $buf = '';
while (sysread(STDIN, my $c, 4096)) {
  if (open(my $keys, '>>', "$ENV{HOME}/fake-claude-keys-$ENV{FAKE_SESSION}")) { print $keys $c; close $keys; }
  $buf .= $c;
  $buf =~ s/\x1b\[[0-9;]*[A-Za-z~]//g;
  $buf =~ s/\x1b//g;
  next unless $buf =~ /\r/;
  if ($buf =~ m{^Write a handoff brief to (\S+) for} && $mode ne 'nobrief') {
    if (open(my $brief, '>', $1)) { print $brief "# Handoff\n\nCarry on with the importer.\n"; close $brief; }
  }
  if ($buf =~ m{^/compact}) {
    if (open(my $log, '>>', "$ENV{HOME}/fake-claude-typed-$ENV{FAKE_SESSION}")) { print $log "$buf\n"; close $log; }
    if ($mode eq 'compacts') {
      open(my $f, '>>', $t) or die;
      print $f "{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n";
      close $f;
    } elsif ($mode eq 'busy') {
      $busy = 1;
    }
  }
  $buf = '';
  draw();
}
