# bead: `bead install -L DIR` (and with --frozen) replaces DIR as a whole, so it only takes
# a DIR bead made (.bead-rollout), a missing one, or an empty one (empty directories only).
# Anything else, a local::lib cpanm made included (PER-201), is refused before the build and
# before the snapshot, its checksums and env.json are written, and DIR is left as it was.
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
like $app->stderr, qr/dest isn't empty and wasn't made by bead install -L \(it has lib\/Project\.pm, and no \.bead-rollout\); not replacing it/, "... and says why";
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
like $app->stderr, qr/\(it has notes\.txt, and no \.bead-rollout\)/;
ok $app->dir->child('other/notes.txt')->exists;
$unchanged->("install -L other");

# a local::lib cpanm made, every file in a .packlist, isn't bead's: it's refused and left
# exactly as it was
my $files = sub {
    my $root = $app->dir->child(shift);
    my @f;
    $root->visit(sub { push @f, $_[0]->relative($root) . ($_[0]->is_dir ? "/" : "") }, { recurse => 1 });
    [sort @f];
};
$app->cmd($bead, "cpanm", "-nq", "-L", "cpanm-lib", "Try::Tiny", "Class::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('cpanm-lib/lib/perl5/Class/Tiny.pm')->exists, "cpanm -L made a lib";
ok !$app->dir->child('cpanm-lib/.bead-rollout')->exists, "... with no rollout mark";
my $cpanm_lib = $files->('cpanm-lib');
for my $f ([], ["--frozen"]) {
    $app->cmd($bead, "install", @$f, "-L", "cpanm-lib");
    isnt $app->exit_code, 0, "install @$f -L into a cpanm-made lib fails";
    like $app->stderr, qr/cpanm-lib isn't empty and wasn't made by bead install -L \(it has lib\/perl5\/.*, and no \.bead-rollout\); not replacing it\. bead install -L replaces the directory as a whole: remove \S*cpanm-lib first, or roll out somewhere else\. To add modules to a local::lib instead, use bead lib install -L \S*cpanm-lib MODULE\./, "... and says why and what to do";
    is_deeply $files->('cpanm-lib'), $cpanm_lib, "... leaving every file as it was";
    $unchanged->("install @$f -L cpanm-lib");
}

# bead lib install -L still adds to it, as cpanm -L does
$app->cmd($bead, "lib", "install", "-L", "cpanm-lib", "Role::Tiny");
is $app->exit_code, 0, "lib install -L adds to a cpanm-made lib" or diag $app->stderr;
ok $app->dir->child('cpanm-lib/lib/perl5/Role/Tiny.pm')->exists, "... the new module";
ok $app->dir->child('cpanm-lib/lib/perl5/Class/Tiny.pm')->exists, "... keeping what was there";
ok !$app->dir->child('cpanm-lib/.bead-rollout')->exists, "... and not marking it";

# a lib an earlier rollout made is replaced, whatever is in it
$app->cmd($bead, "install", "-L", "bead-lib");
is $app->exit_code, 0, "install -L into a new lib" or diag $app->stderr;
ok $app->dir->child('bead-lib/.bead-rollout')->exists, "... marks it";
ok $app->dir->child('bead-lib/lib/perl5/Class/Tiny.pm')->exists;
$app->dir->child('bead-lib/lib/perl5/Stray.pm')->spew("1;\n");
$app->dir->child('bead-lib/.bead-rollout')->spew("Stray-1.0\n");
$app->cmd($bead, "install", "--frozen", "-L", "bead-lib");
is $app->exit_code, 0, "a marked lib is replaced" or diag $app->stderr;
ok !$app->dir->child('bead-lib/lib/perl5/Stray.pm')->exists, "... as a whole";
ok $app->dir->child('bead-lib/lib/perl5/Try/Tiny.pm')->exists;

# an empty one, too
$app->dir->child('empty/lib')->mkpath;
$app->cmd($bead, "install", "--frozen", "-L", "empty");
is $app->exit_code, 0, "a lib of empty directories is replaced" or diag $app->stderr;
ok $app->dir->child('empty/lib/perl5/Try/Tiny.pm')->exists;

done_testing;
