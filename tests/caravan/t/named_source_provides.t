# caravan: a source named for a module (Foo@SOURCE, or a cpanfile url/dist/git pin) that doesn't
# seem to have the module is a warning, and the install carries on. What counts: META's
# provides, the packages found, or the module's .pm whatever the indexing metadata says (a
# partial provides, a no_index package). A dist that may make the module in its build (a
# .pm.PL) is checked after it. A built dist is checked by its artifact. Each name for the same
# source is checked. A URL with authors/id/ that isn't a PAUSE path is a plain archive URL.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Socket::INET;

my $app = cli();
my $dir = $app->dir;
local $ENV{CARAVAN_TEST_SITE_DIR} = $dir->child('site')->stringify;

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
my $partial = dist('Caravan-Test-Np', qq({"name":"Caravan-Test-Np","version":"1","meta-spec":{"version":2},"provides":{"Caravan::Test::Np":{"file":"lib/Caravan/Test/Np.pm","version":"1"}}}\n),
    'lib/Caravan/Test/Np.pm' => $pm->('Caravan::Test::Np'), 'lib/Caravan/Test/Np/Backend.pm' => $pm->('Caravan::Test::Np::Backend'));
$app->run("lib", "install", "-l", "l1", "Caravan::Test::Np::Backend\@$partial");
is $app->exit_code, 0, "a module META's partial provides leaves out" or diag $app->stderr;
unlike $app->stderr, qr/doesn't seem to provide/, "... no warning";
ok $dir->child('l1/lib/perl5/Caravan/Test/Np/Backend.pm')->exists, "... is installed";

# a package META's no_index hides
my $hidden = dist('Caravan-Test-Nx', qq({"name":"Caravan-Test-Nx","version":"1","meta-spec":{"version":2},"no_index":{"package":["Caravan::Test::Nx::Inner"]}}\n),
    'lib/Caravan/Test/Nx.pm' => $pm->('Caravan::Test::Nx'), 'lib/Caravan/Test/Nx/Inner.pm' => $pm->('Caravan::Test::Nx::Inner'));
$app->run("lib", "install", "-l", "l2", "Caravan::Test::Nx::Inner\@$hidden");
is $app->exit_code, 0, "a no_index package" or diag $app->stderr;
unlike $app->stderr, qr/doesn't seem to provide/, "... no warning";

# built already: the artifact's files answer, as the source's did
$app->run("lib", "install", "-l", "l3", "Caravan::Test::Np::Backend\@$partial");
is $app->exit_code, 0, "a module from a cached artifact, not in its provides" or diag $app->stderr;
ok $dir->child('l3/lib/perl5/Caravan/Test/Np/Backend.pm')->exists;
unlike $app->stderr, qr/doesn't seem to provide/, "... no warning";
$app->run("lib", "install", "-l", "l3", "Caravan::Test::Np::Missing\@$partial");
is $app->exit_code, 0, "a module the cached artifact hasn't got: installs" or diag $app->stderr;
like $app->stderr, qr{^warning: \S*src/Caravan-Test-Np-1 doesn't seem to provide Caravan::Test::Np::Missing \(it provides Caravan::Test::Np\)$}m, "... with a warning" or diag $app->stderr;

# a .pm.PL may make the module: the build is checked, not the source
my $gen = dist('Caravan-Test-Gn', undef,
    'lib/Caravan/Test/Gn.pm' => $pm->('Caravan::Test::Gn'),
    'Makefile.PL' => q{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan-Test-Gn", VERSION => "1", PL_FILES => {"lib/Caravan/Test/Gn/Made.pm.PL" => '$(INST_LIB)/Caravan/Test/Gn/Made.pm'});} . "\n",
    'lib/Caravan/Test/Gn/Made.pm.PL' => qq{open my \$f, '>', \$ARGV[-1] or die; print \$f "package Caravan::Test::Gn::Made;\\nour \\\$VERSION = '1';\\n1;\\n";\n});
$app->run("lib", "install", "-l", "l4", "Caravan::Test::Gn::Made\@$gen");
is $app->exit_code, 0, "a module its build makes" or diag $app->stderr;
unlike $app->stderr, qr/doesn't seem to provide/, "... no warning";
ok $dir->child('l4/lib/perl5/Caravan/Test/Gn/Made.pm')->exists, "... is installed";
$app->run("lib", "install", "-l", "l5", "Caravan::Test::Gn::Nope\@$gen");
is $app->exit_code, 0, "a module the build doesn't make: installs" or diag $app->stderr;
like $app->stderr, qr{doesn't seem to provide Caravan::Test::Gn::Nope}, "... with a warning after the build" or diag $app->stderr;
ok $dir->child('l5/lib/perl5/Caravan/Test/Gn.pm')->exists, "... and the dist is installed";

# a look warns, and opens the shell
{
    my $started = $dir->child('shell-started');
    my $shell = $dir->child('shell');
    $shell->spew("#!/bin/sh\ntouch '$started'\n");
    chmod 0755, $shell;
    local $ENV{SHELL} = "$shell";
    $app->run("lib", "look", "Caravan::Test::Np::Missing\@$partial");
    is $app->exit_code, 0, "lib look Foo\@SOURCE without Foo" or diag $app->stderr;
    like $app->stderr, qr{doesn't seem to provide Caravan::Test::Np::Missing}, "... warns" or diag $app->stderr;
    ok $started->exists, "... and opens the shell";
}

# two names for one source: each is checked, whichever builds first
my $two = dist('Caravan-Test-Tw', undef, 'lib/Caravan/Test/Tw.pm' => $pm->('Caravan::Test::Tw'));
for my $order (["Caravan::Test::Tw\@$two", "Caravan::Test::Tw::Gone\@$two"], ["Caravan::Test::Tw::Gone\@$two", "Caravan::Test::Tw\@$two"]) {
    $app->run("lib", "install", "-j", "1", "-l", "l8", "--reinstall", @$order);
    is $app->exit_code, 0, "@$order" or diag $app->stderr;
    my @w = $app->stderr =~ /doesn't seem to provide (\S+)/g;
    is_deeply \@w, ["Caravan::Test::Tw::Gone"], "... warns once, for the name it hasn't got" or diag $app->stderr;
}

# the source given bare too: the named one is checked whichever is built first
for my $order ([$two, "Caravan::Test::Tw::Gone\@$two"], ["Caravan::Test::Tw::Gone\@$two", $two], [$gen, "Caravan::Test::Gn::Nope\@$gen"], ["Caravan::Test::Gn::Nope\@$gen", $gen]) {
    $app->run("lib", "install", "-j", "1", "-l", "l9", "--reinstall", @$order);
    is $app->exit_code, 0, "@$order" or diag $app->stderr;
    my @w = $app->stderr =~ /doesn't seem to provide (\S+)/g;
    is scalar(@w), 1, "... warns once" or diag $app->stderr;
    like $w[0] // '', qr/::(Gone|Nope)$/, "... for the name it hasn't got";
}

# a source checked after its build, whose build fails: the other names still hear
my $broken = dist('Caravan-Test-Bk', undef,
    'Makefile.PL' => qq{die "broken";\n},
    'lib/Caravan/Test/Bk/Made.pm.PL' => "1;\n");
$app->run("lib", "install", "-j", "1", "-l", "l10", $broken, "Caravan::Test::Bk::Gone\@$broken");
isnt $app->exit_code, 0, "a source whose build fails";
like $app->stderr, qr{doesn't seem to provide Caravan::Test::Bk::Gone}, "... the name waiting on it is checked" or diag $app->stderr;

# an archive URL with authors/id/ in it that isn't a PAUSE path: a plain archive URL
my $tarball = $dir->child('Caravan-Test-Np-1.tar.gz');
system("tar", "-C", $dir->child('src'), "-czf", $tarball, "Caravan-Test-Np-1") == 0 or die;
my $server = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
my $port = $server->sockport;
my $pid = fork // die $!;
if (!$pid) {
    while (my $c = $server->accept) {
        my $req = <$c> // next;
        while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
        if ($req =~ m{^GET /authors/id/releases/Caravan-Test-Np-1\.tar\.gz }) {
            my $body = $tarball->slurp_raw;
            print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
        } else {
            print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        }
        close $c;
    }
    exit 0;
}
END { kill 'TERM', $pid if $pid }
my $url = "http://127.0.0.1:$port/authors/id/releases/Caravan-Test-Np-1.tar.gz";
$app->run("lib", "install", "-l", "l7", $url);
is $app->exit_code, 0, "a non-CPAN URL with authors/id/ in it" or diag $app->stderr;
ok $dir->child('l7/lib/perl5/Caravan/Test/Np.pm')->exists, "... is installed from the URL";
$app->write_cpanfile("requires 'Caravan::Test::Np', url => '$url';\n");
$app->run("install");
is $app->exit_code, 0, "... and as a cpanfile url" or diag $app->stderr;

done_testing;
