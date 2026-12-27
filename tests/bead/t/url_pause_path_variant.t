# bead: the build of another host's archive under a PAUSE release's name
# (url_pause_path_other_host.t) answers only that archive's url. It was an ordinary build of
# the release to everything else: a module only the other archive has resolved to it by
# name. And `bead install --cached` asked the url's host for the archive to compare the
# build with: offline, vendor/cache's archive or the download cache's is the url's, and
# with neither the install fails without a request.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();
my $files = Path::Tiny->tempdir;
my $seen = $files->child('requests');
my $path = 'authors/id/L/LO/LOCAL/Bead-Test-UrlVar-1.tar.gz';

sub mirror {
    my ($name, $says, $extra) = @_;
    my $build = $files->child("build-$name/Bead-Test-UrlVar-1");
    $build->child('lib/Bead/Test')->mkpath;
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::UrlVar", VERSION => "1");\n});
    $build->child('lib/Bead/Test/UrlVar.pm')->spew(qq{package Bead::Test::UrlVar;\nour \$VERSION = "1";\nsub from { "$says" }\n1;\n});
    $build->child('lib/Bead/Test/UrlVarExtra.pm')->spew(qq{package Bead::Test::UrlVarExtra;\nour \$VERSION = "1";\n1;\n}) if $extra;
    my $root = $files->child("www/$name");
    $root->child($path)->parent->mkpath;
    system("tar", "-C", $files->child("build-$name"), "-czf", $root->child($path), "Bead-Test-UrlVar-1") == 0 or die;
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Bead::Test::UrlVar", 1, "L/LO/LOCAL/Bead-Test-UrlVar-1.tar.gz");
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
    $root;
}
my $one = mirror(one => 'one');
mirror(other => 'other', 1);
# a second host with the first's archive, byte for byte
$files->child("www/same/$path")->parent->mkpath;
$one->child($path)->copy($files->child("www/same/$path"));

my $server = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
my $port = $server->sockport;
my $pid = fork // die $!;
if (!$pid) {
    while (my $c = $server->accept) {
        my $req = <$c> // next;
        while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
        $seen->append($req);
        my ($p) = $req =~ m{^\w+ /(\S+)};
        my $f = $files->child("www/" . ($p // ''));
        if (defined $p && $p !~ /\.\./ && -f $f) {
            my $body = $f->slurp_raw;
            print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
        } else {
            print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        }
        close $c;
    }
    exit 0;
}
END { kill 'TERM', $pid if $pid }
my $host = "http://127.0.0.1:$port";

my $app = cli(clean => 1);
sub project {
    my $p = cli(clean => 1);
    $p->dir->child('.state')->remove_tree({ safe => 0 });
    symlink $app->dir->child('.state'), $p->dir->child('.state') or die $!;
    $p;
}
sub from {
    my $p = shift;
    $p->cmd($bead, "exec", "perl", "-MBead::Test::UrlVar", "-e", "print Bead::Test::UrlVar->from");
    $p->stdout;
}
sub asked { $seen->exists ? scalar(grep m{Bead-Test-UrlVar}, $seen->lines) : 0 }

# the release, from a mirror's index; then another host's archive of that name
$app->write_cpanfile("mirror 'file:$one';\nrequires 'Bead::Test::UrlVar';\n");
$app->cmd_ok($bead, 'install');
my $c = project();
$c->write_cpanfile("requires 'Bead::Test::UrlVar', url => '$host/other/$path';\n");
$c->cmd_ok($bead, 'install');
is from($c), "other", "the other host's archive has its own build";
is asked(), 1, "fetched once";
$c->cmd_ok($bead, 'install');
is asked(), 1, "and not again: the download cache has it";

subtest "the url's build isn't the release's to anyone else" => sub {
    # only the other host's archive has this module: the mirror's index doesn't know it
    my $g = project();
    $g->write_cpanfile("mirror 'file:$one';\nrequires 'Bead::Test::UrlVarExtra';\n");
    $g->cmd($bead, 'install');
    isnt $g->exit_code, 0, "a module only the url's archive has isn't found by name" or diag $g->stdout, $g->stderr;
    my $h = project();
    $h->write_cpanfile("mirror 'file:$one';\nrequires 'Bead::Test::UrlVar';\n");
    $h->cmd_ok($bead, 'install');
    is from($h), "one", "and the release by name is the release";
};

subtest '--cached asks no host' => sub {
    # packaged from a mirror; then the cpanfile names the release's archive by a url on
    # another host
    my $k = project();
    $k->write_cpanfile("mirror 'file:$one';\nrequires 'Bead::Test::UrlVar';\n");
    $k->cmd_ok($bead, 'install');
    $k->cmd_ok($bead, 'package');
    ok $k->dir->child("vendor/cache/$path")->is_file, "vendor/cache has the archive";
    $k->write_cpanfile("requires 'Bead::Test::UrlVar', url => '$host/same/$path';\n");
    $k->dir->child('local')->remove_tree({ safe => 0 });
    my $before = asked();
    $k->cmd($bead, 'install', '--cached');
    is $k->exit_code, 0, "installs with the archive in vendor/cache" or diag $k->stdout, $k->stderr;
    is from($k), "one";
    is asked(), $before, "without a request to the url's host";
    # nor when the archive is nowhere: the build isn't taken for the url's unchecked
    $k->dir->child("vendor/cache/$path")->remove;
    $k->dir->child('local')->remove_tree({ safe => 0 });
    $k->cmd($bead, 'install', '--cached');
    isnt $k->exit_code, 0, "with the archive nowhere, it fails";
    is asked(), $before, "and still asks no host" or diag $k->stdout, $k->stderr;
};

done_testing;
