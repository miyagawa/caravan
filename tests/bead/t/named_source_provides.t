# bead: a source named for a module (Foo@SOURCE, or a cpanfile url/dist/git pin) must have
# the module, and it's checked before the build: META's provides, the packages found, or the
# module's .pm whatever the indexing metadata says (a partial provides, a no_index package).
# One that may make the module in its build (a .pm.PL) is checked after it. A built dist is
# checked by its artifact. A look checks before the shell starts.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

my $app = cli();
my $dir = $app->dir;
local $ENV{BEAD_TEST_SITE_DIR} = $dir->child('site')->stringify;

# a dist with $files (path => body), a Makefile.PL and META $meta (or none)
sub dist {
    my ($name, $meta, %files) = @_;
    my $root = $dir->child("src/$name-1");
    $root->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$name", VERSION => "1");\n});
    for my $f (keys %files) {
        $root->child($f)->parent->mkpath;
        $root->child($f)->spew($files{$f});
    }
    $root->child('META.json')->spew($meta) if $meta;
    "./src/$name-1";
}
my $pm = sub { "package $_[0];\nour \$VERSION = '1';\n1;\n" };

# META lists only the main package: a submodule's .pm is still there to install
my $partial = dist('Bead-Test-Np', qq({"name":"Bead-Test-Np","version":"1","meta-spec":{"version":2},"provides":{"Bead::Test::Np":{"file":"lib/Bead/Test/Np.pm","version":"1"}}}\n),
    'lib/Bead/Test/Np.pm' => $pm->('Bead::Test::Np'), 'lib/Bead/Test/Np/Backend.pm' => $pm->('Bead::Test::Np::Backend'));
$app->run("lib", "install", "-l", "l1", "Bead::Test::Np::Backend\@$partial");
is $app->exit_code, 0, "a module META's partial provides leaves out" or diag $app->stderr;
ok $dir->child('l1/lib/perl5/Bead/Test/Np/Backend.pm')->exists, "... is installed";

# a package META's no_index hides
my $hidden = dist('Bead-Test-Nx', qq({"name":"Bead-Test-Nx","version":"1","meta-spec":{"version":2},"no_index":{"package":["Bead::Test::Nx::Inner"]}}\n),
    'lib/Bead/Test/Nx.pm' => $pm->('Bead::Test::Nx'), 'lib/Bead/Test/Nx/Inner.pm' => $pm->('Bead::Test::Nx::Inner'));
$app->run("lib", "install", "-l", "l2", "Bead::Test::Nx::Inner\@$hidden");
is $app->exit_code, 0, "a no_index package" or diag $app->stderr;

# built already: the artifact's files answer, as the source's did
$app->run("lib", "install", "-l", "l3", "Bead::Test::Np::Backend\@$partial");
is $app->exit_code, 0, "a module from a cached artifact, not in its provides" or diag $app->stderr;
ok $dir->child('l3/lib/perl5/Bead/Test/Np/Backend.pm')->exists;
$app->run("lib", "install", "-l", "l3", "Bead::Test::Np::Missing\@$partial");
isnt $app->exit_code, 0, "a module the cached artifact hasn't got";
like $app->stderr, qr{Bead-Test-Np-1 doesn't provide Bead::Test::Np::Missing \(it provides Bead::Test::Np\)}, "... says so" or diag $app->stderr;

# a .pm.PL may make the module: the build is checked, not the source
my $gen = dist('Bead-Test-Gn', undef,
    'lib/Bead/Test/Gn.pm' => $pm->('Bead::Test::Gn'),
    'Makefile.PL' => q{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead-Test-Gn", VERSION => "1", PL_FILES => {"lib/Bead/Test/Gn/Made.pm.PL" => '$(INST_LIB)/Bead/Test/Gn/Made.pm'});} . "\n",
    'lib/Bead/Test/Gn/Made.pm.PL' => qq{open my \$f, '>', \$ARGV[-1] or die; print \$f "package Bead::Test::Gn::Made;\\nour \\\$VERSION = '1';\\n1;\\n";\n});
$app->run("lib", "install", "-l", "l4", "Bead::Test::Gn::Made\@$gen");
is $app->exit_code, 0, "a module its build makes" or diag $app->stderr;
ok $dir->child('l4/lib/perl5/Bead/Test/Gn/Made.pm')->exists, "... is installed";
$app->run("lib", "install", "-l", "l5", "Bead::Test::Gn::Nope\@$gen");
isnt $app->exit_code, 0, "a module the build doesn't make";
like $app->stderr, qr{doesn't provide Bead::Test::Gn::Nope}, "... is refused after the build" or diag $app->stderr;
ok !$dir->child('l5/lib/perl5/Bead/Test/Gn.pm')->exists, "... and nothing is installed";

# a look checks before the shell starts
{
    my $started = $dir->child('shell-started');
    my $shell = $dir->child('shell');
    $shell->spew("#!/bin/sh\ntouch '$started'\n");
    chmod 0755, $shell;
    local $ENV{SHELL} = "$shell";
    $app->run("lib", "look", "Bead::Test::Np::Missing\@$partial");
    isnt $app->exit_code, 0, "lib look Foo\@SOURCE without Foo";
    like $app->stderr, qr{doesn't provide Bead::Test::Np::Missing}, "... says so" or diag $app->stderr;
    ok !$started->exists, "... and the shell never starts";
    $app->run("lib", "look", "Bead::Test::Np::Backend\@$partial");
    is $app->exit_code, 0, "lib look Foo\@SOURCE with Foo" or diag $app->stderr;
    ok $started->exists, "... opens the shell";
}

done_testing;
