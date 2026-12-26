# bead: `bead install --local` (and with --frozen) replaces local/ as a whole, so it only
# takes a local/ bead made (.bead-rollout), a missing one, or an empty one (empty directories
# only). Anything else, a local::lib cpanm made included (PER-201), is refused before the
# build and before the snapshot, its checksums and env.json are written, and local/ is left
# as it was.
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

my $local = $app->dir->child('local');
my $reset = sub { $local->remove_tree({ safe => 0 }) };

# a lib that isn't bead's: a project's own lib/Project.pm
$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Tiny';\n");
$local->child('lib')->mkpath;
$local->child('lib/Project.pm')->spew("package Project; 1;\n");
$app->cmd($bead, "install", "--local");
isnt $app->exit_code, 0, "install --local into an unmarked local/ with files fails";
like $app->stderr, qr/local isn't empty and wasn't made by bead install --local \(it has lib\/Project\.pm, and no \.bead-rollout\); not replacing it/, "... and says why";
is $local->child('lib/Project.pm')->slurp, "package Project; 1;\n", "... leaving the file";
ok !$local->child('lib/perl5')->exists, "... and the directory as it was";
$unchanged->("install --local");

$app->cmd($bead, "install", "--frozen", "--local");
isnt $app->exit_code, 0, "install --frozen --local into it fails too";
like $app->stderr, qr/not replacing it/;
ok $local->child('lib/Project.pm')->exists, "... leaving the file";

# a file next to the lib directories
$reset->();
$local->child('lib/perl5')->mkpath;
$local->child('notes.txt')->spew("mine\n");
$app->cmd($bead, "install", "--local");
isnt $app->exit_code, 0, "a local/ with another file fails";
like $app->stderr, qr/\(it has notes\.txt, and no \.bead-rollout\)/;
ok $local->child('notes.txt')->exists;
$unchanged->("install --local, notes.txt");

# a local::lib cpanm made, every file in a .packlist, isn't bead's: it's refused and left
# exactly as it was
$reset->();
my $files = sub {
    my @f;
    $local->visit(sub { push @f, $_[0]->relative($local) . ($_[0]->is_dir ? "/" : "") }, { recurse => 1 });
    [sort @f];
};
$app->cmd($bead, "cpanm", "-nq", "-L", "local", "Try::Tiny", "Class::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
ok $local->child('lib/perl5/Class/Tiny.pm')->exists, "cpanm -L made a lib";
ok !$local->child('.bead-rollout')->exists, "... with no rollout mark";
my $cpanm_lib = $files->();
for my $f ([], ["--frozen"]) {
    $app->cmd($bead, "install", @$f, "--local");
    isnt $app->exit_code, 0, "install @$f --local into a cpanm-made lib fails";
    like $app->stderr, qr/local isn't empty and wasn't made by bead install --local \(it has lib\/perl5\/.*, and no \.bead-rollout\); not replacing it\. bead install --local replaces the directory as a whole: remove \S*local first\. To add modules to a local::lib instead, use bead lib install -L \S*local MODULE\./, "... and says why and what to do";
    is_deeply $files->(), $cpanm_lib, "... leaving every file as it was";
    $unchanged->("install @$f --local, cpanm's lib");
}

# bead lib install -L still adds to it, as cpanm -L does
$app->cmd($bead, "lib", "install", "-L", "local", "Role::Tiny");
is $app->exit_code, 0, "lib install -L adds to a cpanm-made lib" or diag $app->stderr;
ok $local->child('lib/perl5/Role/Tiny.pm')->exists, "... the new module";
ok $local->child('lib/perl5/Class/Tiny.pm')->exists, "... keeping what was there";
ok !$local->child('.bead-rollout')->exists, "... and not marking it";

# a lib an earlier rollout made is replaced, whatever is in it
$reset->();
$app->cmd($bead, "install", "--local");
is $app->exit_code, 0, "install --local with no local/" or diag $app->stderr;
ok $local->child('.bead-rollout')->exists, "... marks it";
ok $local->child('lib/perl5/Class/Tiny.pm')->exists;
$local->child('lib/perl5/Stray.pm')->spew("1;\n");
$local->child('.bead-rollout')->spew("Stray-1.0\n");
$app->cmd($bead, "install", "--frozen", "--local");
is $app->exit_code, 0, "a marked lib is replaced" or diag $app->stderr;
ok !$local->child('lib/perl5/Stray.pm')->exists, "... as a whole";
ok $local->child('lib/perl5/Try/Tiny.pm')->exists;

# an empty one, too
$reset->();
$local->child('lib')->mkpath;
$app->cmd($bead, "install", "--frozen", "--local");
is $app->exit_code, 0, "a local/ of empty directories is replaced" or diag $app->stderr;
ok $local->child('lib/perl5/Try/Tiny.pm')->exists;

done_testing;
