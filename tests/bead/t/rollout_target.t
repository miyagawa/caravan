# bead: `bead install -L DIR` (and with --frozen) replaces DIR as a whole, so it only takes
# a DIR bead made (.bead-rollout), an empty one, or a Perl lib an installer made (files under
# lib/perl5 or in its .packlists). Anything else is refused before the build and before the
# snapshot, its checksums and env.json are written, and DIR is left as it was.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();
$app->cmd_ok("git", "init", "-q", ".");
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;

my @state = ('cpanfile.snapshot', 'cpanfile.snapshot.sha256', '.bead/env.json');
my %before = map { $_ => $app->dir->child($_)->slurp_raw } @state;
my $unchanged = sub {
    my $what = shift;
    is_deeply [grep { $app->dir->child($_)->slurp_raw ne $before{$_} } @state], [], "$what: lock files unchanged";
};

# a lib that isn't bead's: a project's own lib/Project.pm
$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Tiny';\n");
$app->dir->child('dest/lib')->mkpath;
$app->dir->child('dest/lib/Project.pm')->spew("package Project; 1;\n");
$app->cmd($bead, "install", "-L", "dest");
isnt $app->exit_code, 0, "install -L into an unmarked lib with files fails";
like $app->stderr, qr/dest isn't empty and wasn't made by bead or a Perl installer \(it has lib\/Project\.pm\); not replacing it/, "... and says why";
is $app->dir->child('dest/lib/Project.pm')->slurp, "package Project; 1;\n", "... leaving the file";
ok !$app->dir->child('dest/lib/perl5')->exists, "... and the directory as it was";
$unchanged->("install -L");

$app->cmd($bead, "install", "--frozen", "-L", "dest");
isnt $app->exit_code, 0, "install --frozen -L into it fails too";
like $app->stderr, qr/not replacing it/;
ok $app->dir->child('dest/lib/Project.pm')->exists, "... leaving the file";

# a file next to the lib directories
$app->dir->child('other/lib/perl5')->mkpath;
$app->dir->child('other/notes.txt')->spew("mine\n");
$app->cmd($bead, "install", "-L", "other");
isnt $app->exit_code, 0, "a lib with another file fails";
like $app->stderr, qr/\(it has notes\.txt\)/;
ok $app->dir->child('other/notes.txt')->exists;
$unchanged->("install -L other");

# what an installer leaves (bead lib install -L, as cpanm -L and Carton) is replaced
$app->cmd($bead, "lib", "install", "-L", "cpanm-lib", "Try::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
ok !$app->dir->child('cpanm-lib/.bead-rollout')->exists, "an installer's lib has no rollout mark";
$app->cmd($bead, "install", "-L", "cpanm-lib");
is $app->exit_code, 0, "an installer's lib is replaced" or diag $app->stderr;
ok $app->dir->child('cpanm-lib/lib/perl5/Class/Tiny.pm')->exists, "... with the rollout";
ok $app->dir->child('cpanm-lib/.bead-rollout')->exists, "... and marked";

# a lib an earlier rollout made is replaced, whatever is in it
$app->dir->child('cpanm-lib/lib/perl5/Stray.pm')->spew("1;\n");
$app->dir->child('cpanm-lib/.bead-rollout')->spew("Stray-1.0\n");
$app->cmd($bead, "install", "--frozen", "-L", "cpanm-lib");
is $app->exit_code, 0, "a marked lib is replaced" or diag $app->stderr;
ok !$app->dir->child('cpanm-lib/lib/perl5/Stray.pm')->exists, "... as a whole";
ok $app->dir->child('cpanm-lib/lib/perl5/Try/Tiny.pm')->exists;

# an empty one, too
$app->dir->child('empty/lib')->mkpath;
$app->cmd($bead, "install", "--frozen", "-L", "empty");
is $app->exit_code, 0, "a lib of empty directories is replaced" or diag $app->stderr;
ok $app->dir->child('empty/lib/perl5/Try/Tiny.pm')->exists;

done_testing;
