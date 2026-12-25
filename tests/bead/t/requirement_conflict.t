# bead: a cpanfile whose requirements can't be merged fails, as CPAN::Meta::Requirements
# croaks in Module::CPANfile's prereqs_with and merged_requirements: a feature's `>= 2`
# against the cpanfile's `== 0.30` is an error naming the module, both requirements and
# where each comes from, not an install of 0.30. So is a version CMR can't read (`0.x`),
# which bead's lenient version parser would read as 0 (any version). Nothing is written
# (no snapshot, local/ or .bead/ environment).
#
# A dist's own META is merged as strictly (cpanm croaks): phases that can't share a
# requirement fail that dist, naming it, and what depends on it fails as a dependent. Its
# `conflicts` aren't requirements and fail nothing.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

# what the run left in the project: the harness's .state and the project lock aside
my $files = sub {
    my $app = shift;
    my @f;
    $app->dir->visit(sub {
        my $rel = $_[0]->relative($app->dir);
        push @f, $rel if $_[0]->is_file && $rel !~ m{^\.state/} && $rel ne ".bead/lock";
    }, { recurse => 1 });
    join " ", sort @f;
};

my $fails = sub {
    my($cf, $args, $msg, $name) = @_;
    my $app = cli(clean => 1);
    $app->write_cpanfile($cf);
    $app->cmd($bead, @$args);
    isnt $app->exit_code, 0, "$name: fails";
    like $app->stderr, $msg, "$name: says why";
    is $files->($app), "cpanfile", "$name: writes nothing" or diag $app->stderr;
};

my $feature = <<'CF';
requires 'Try::Tiny', '== 0.30';
feature 'pg', 'PostgreSQL' => sub {
    requires 'Try::Tiny', '>= 2';
};
CF
my $conflict = qr/conflicting requirements for Try::Tiny: the cpanfile requires Try::Tiny == 0\.30, and feature 'pg' requires Try::Tiny >= 2 \(minimum 2 exceeds exact specification 0\.30\)/;
# the snapshot covers every feature, so a plain install merges them too
$fails->($feature, ["install"], $conflict, "plain install");
$fails->($feature, ["install", "--all-features"], $conflict, "--all-features");
$fails->($feature, ["install", "--feature", "pg"], $conflict, "--feature pg");
$fails->($feature, ["cpanm", "--installdeps", "-L", "local", "--with-all-features", "."], $conflict, "cpanm --with-all-features");

$fails->(<<'CF', ["install", "--all-features"], qr/the cpanfile and feature 'a' require Try::Tiny >= 0\.20, < 0\.25, and feature 'b' requires Try::Tiny >= 0\.30 \(minimum 0\.30 exceeds maximum 0\.25\)/, "two features");
requires 'Try::Tiny', '0.20';
feature 'a', 'A' => sub { requires 'Try::Tiny', '< 0.25' };
feature 'b', 'B' => sub { requires 'Try::Tiny', '0.30' };
CF

$fails->(<<'CF', ["install"], qr/conflicting requirements for Try::Tiny: the cpanfile requires Try::Tiny == 0\.30 on runtime, and Try::Tiny >= 2 on test/, "phases");
requires 'Try::Tiny', '== 0.30';
on test => sub { requires 'Try::Tiny', '>= 2' };
CF

$fails->(<<'CF', ["install"], qr/cpanfile: Try::Tiny: invalid version '0\.x' in requirement '>= 0\.x'/, "an unparsable version");
requires 'Try::Tiny', '>= 0.x';
CF

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my($name, $makefile_pl) = @_;
    (my $module = $name) =~ s/-/::/g;
    my $dir = "$src/$name-0.01";
    mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Bead";
    (my $path = $module) =~ s{::}{/}g;
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module; our \$VERSION = '0.01'; 1;\n"; close $pm;
    open my $mf, ">", "$dir/Makefile.PL" or die; print $mf $makefile_pl; close $mf;
    system("tar", "czf", "$dir.tar.gz", "-C", $src, "$name-0.01") == 0 or die;
    "$dir.tar.gz";
}
my $conflict_dist = dist("Bead-Conflict", <<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Bead::Conflict', VERSION => '0.01',
  BUILD_REQUIRES => { 'Bead::Nowhere' => '2' },
  META_MERGE => { 'meta-spec' => { version => 2 }, prereqs => {
    runtime => { requires => { 'Bead::Nowhere' => '== 1.0' }, conflicts => { 'Bead::Gone' => '== 1.0' } },
    build => { conflicts => { 'Bead::Gone' => '< 0.5' } } } });
PL
my $needs = dist("Bead-NeedsConflict", "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead::NeedsConflict', VERSION => '0.01', PREREQ_PM => { 'Bead::Conflict' => 0 });\n");
{
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Conflict', url => 'file://$conflict_dist';\nrequires 'Bead::NeedsConflict', url => 'file://$needs';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "a dist's conflicting phases: fails";
    my $err = $app->stderr;
    my $msg = qr/Bead-Conflict-0\.01: conflicting requirements for Bead::Nowhere: build requires >= 2, and runtime requires == 1\.0 \(exact specification 1\.0 outside of range '2'\)/;
    like $err, $msg, "names the dist, the module, both requirements and phases";
    my @n = $err =~ /$msg/g;
    is scalar(@n), 1, "once" or diag $err;
    like $err, qr/^error: Bead-NeedsConflict-0\.01 \(for Bead::NeedsConflict\) wasn't built: what it needs failed \(Bead::Conflict\)$/m, "its dependent fails";
    unlike $err, qr/Bead::Gone/, "its conflicts aren't merged";
    unlike $err, qr/Bead::Nowhere isn't on CPAN|Couldn't find module or a distribution Bead::Nowhere/, "nothing looked up for it";
}

done_testing;
