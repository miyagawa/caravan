# bead: `bead install --local` (and with --frozen) replaces the modules in the project's
# local/ (lib/perl5, bin, man) as a whole, and leaves what no rollout put there. It takes a
# local/ bead made (.bead-rollout), a missing or empty one, and one an installer filled
# (cpanm -L local, Carton), as `bead carton install` does. An unmarked local/ with files no
# installer put in its lib/, bin/, man/ or share/ is refused before the build and before the
# snapshot, its checksums and env.json are written, and left as it was. A rollout that fails
# leaves the old local/.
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
like $app->stderr, qr/local isn't empty and wasn't made by bead or a Perl installer \(it has lib\/Project\.pm\); not replacing it\. Move those files out, or remove it$/m, "... and says why";
is $local->child('lib/Project.pm')->slurp, "package Project; 1;\n", "... leaving the file";
ok !$local->child('lib/perl5')->exists, "... and the directory as it was";
$unchanged->("install --local");

$app->cmd($bead, "install", "--frozen", "--local");
isnt $app->exit_code, 0, "install --frozen --local into it fails too";
like $app->stderr, qr/not replacing it/;
ok $local->child('lib/Project.pm')->exists, "... leaving the file";

# a file next to the lib directories isn't the rollout's: it's left alone (Carton #248)
$reset->();
$local->child('lib/perl5')->mkpath;
$local->child('notes.txt')->spew("mine\n");
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd($bead, "install", "--frozen", "--local");
is $app->exit_code, 0, "a local/ with a file next to lib/ is taken" or diag $app->stderr;
is $local->child('notes.txt')->slurp, "mine\n", "... keeping the file";
ok $local->child('lib/perl5/Try/Tiny.pm')->exists;
$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Tiny';\n");

# a local::lib cpanm made, every file in a .packlist, is taken over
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

# bead lib install -L adds to it, as cpanm -L does, and never replaces it
$app->cmd($bead, "lib", "install", "-L", "local", "Role::Tiny");
is $app->exit_code, 0, "lib install -L adds to a cpanm-made lib" or diag $app->stderr;
ok $local->child('lib/perl5/Role/Tiny.pm')->exists, "... the new module";
ok $local->child('lib/perl5/Class/Tiny.pm')->exists, "... keeping what was there";
ok !$local->child('.bead-rollout')->exists, "... and not marking it";

# a rollout that fails (its ExtUtils::Install puts nothing in place) leaves it as it was
my $cpanm_lib = $files->();
my $hook = $app->dir->child('hook');
$hook->mkpath;
$hook->child('InstallNothing.pm')->spew(<<'PERL');
package InstallNothing;
use strict;
use Cwd ();
use ExtUtils::Install ();
no warnings 'redefine';
my $install = \&ExtUtils::Install::install;
*ExtUtils::Install::install = sub {
    return 1 if Cwd::getcwd() =~ m{/builds/.+/Class-Tiny-[^/]+\z};
    goto &$install;
};
1;
PERL
$app->cmd("env", "PERL5OPT=-I$hook -MInstallNothing", $bead, "install", "--local");
isnt $app->exit_code, 0, "a rollout that fails";
is_deeply $files->(), $cpanm_lib, "... leaves every file of the old local/ as it was";
is_deeply [grep { /^\.local\./ } map { $_->basename } $app->dir->children], [], "... and nothing next to it";
$unchanged->("a failed rollout over cpanm's lib");

$app->cmd($bead, "install", "--local");
is $app->exit_code, 0, "install --local takes over a cpanm-made local/" or diag $app->stderr;
ok $local->child('.bead-rollout')->exists, "... marks it";
ok $local->child('lib/perl5/Class/Tiny.pm')->exists, "... with the project's modules";
ok !$local->child('lib/perl5/Role/Tiny.pm')->exists, "... and nothing else: it's replaced as a whole";
# the rollout writes install records of its own for the project's dists, not cpanm's others
ok !$local->child("lib/perl5/$_")->exists, "... no $_ of cpanm's" for grep { m{\.packlist$|\.meta/(?!(?:Class|Try)-Tiny-)} } map { s{^lib/perl5/}{}r } grep { !m{/$} } @$cpanm_lib;
ok glob("$local/lib/perl5/*/.meta/Class-Tiny-*/install.json"), "... and the rollout's install records";

# and with --frozen
$reset->();
$app->cmd($bead, "cpanm", "-nq", "-L", "local", "Role::Tiny");
$app->cmd($bead, "install", "--frozen", "--local");
is $app->exit_code, 0, "install --frozen --local takes one over too" or diag $app->stderr;
ok !$local->child('lib/perl5/Role/Tiny.pm')->exists;
ok $local->child('lib/perl5/Try/Tiny.pm')->exists;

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

# but what's in it that no rollout put there stays (Carton #248): a file next to lib/, one
# in lib/ beside lib/perl5, and one in bin/ that none of the rolled-out dists installs;
# a dist's script goes with the dist
$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Module::CPANfile';\n");
$app->cmd($bead, "install", "--local");
is $app->exit_code, 0 or diag $app->stderr;
ok $local->child('bin/cpanfile-dump')->exists, "a dist's script is rolled out";
my %mine = ('notes.txt' => "mine\n", 'bin/mine' => "#!/bin/sh\n", 'lib/App.pm' => "1;\n", 'cache/x' => "x\n");
$local->child($_)->touchpath->spew($mine{$_}) for keys %mine;
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd($bead, "install", "--local");
is $app->exit_code, 0, "a repeat install" or diag $app->stderr;
ok !$local->child('bin/cpanfile-dump')->exists, "... removes the script of the dist it no longer has";
ok !$local->child('lib/perl5/Module/CPANfile.pm')->exists, "... and its modules";
is $local->child($_)->slurp, $mine{$_}, "... keeps local/$_" for sort keys %mine;
is_deeply [grep { /^\.local\./ } map { $_->basename } $app->dir->children], [], "... and leaves nothing next to it";

# a local/ that's a link stays one: the lib it points to is swapped
$reset->();
my $real = $app->dir->child('real-local');
$real->mkpath;
symlink "real-local", "$local" or die $!;
$app->cmd($bead, "install", "--frozen", "--local");
is $app->exit_code, 0, "a linked local/" or diag $app->stderr;
ok -l "$local", "... is still a link";
ok $real->child('lib/perl5/Try/Tiny.pm')->exists, "... to the lib with the modules";
is_deeply [grep { /^\.local\./ } map { $_->basename } $app->dir->children], [], "... and nothing is left next to it";
unlink "$local" or die $!;
$real->remove_tree({ safe => 0 });

# an empty one, too
$reset->();
$local->child('lib')->mkpath;
$app->cmd($bead, "install", "--frozen", "--local");
is $app->exit_code, 0, "a local/ of empty directories is replaced" or diag $app->stderr;
ok $local->child('lib/perl5/Try/Tiny.pm')->exists;

done_testing;
