# caravan: a dist's archive is looked up in the download cache under its own mirror's
# namespace only. Another namespace with an archive at the same PAUSE path (another
# team's DarkPAN on the same host, a host-wide namespace from before mirrors were keyed
# by their full url, CPAN's) isn't taken for it: not by `caravan package` when the lock has
# no hash for it, nor for the hash an older artifact without one gets locked with
# (PER-176). The mirror is served over http, as a file: mirror's archives aren't cached.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Archive::Tar;
use Digest::SHA;
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use JSON::PP;
use Path::Tiny ();

my $app = cli(clean => 1);
my $state = $app->dir->child('.state');   # CARAVAN_CACHE_DIR is .state/cache
my $files = Path::Tiny->tempdir;          # what the server serves, by file name

my $tar = Archive::Tar->new;
$tar->add_data("Caravan-Test-Ns-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Ns", VERSION => "1");\n});
$tar->add_data("Caravan-Test-Ns-1/lib/Caravan/Test/Ns.pm", qq{package Caravan::Test::Ns;\nour \$VERSION = "1";\n1;\n});
$tar->write($files->child("Caravan-Test-Ns-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Caravan::Test::Ns', 1, 'L/LO/LOCAL/Caravan-Test-Ns-1.tar.gz');
gzip \$text => $files->child('02packages.details.txt.gz')->stringify or die $GzipError;
my $real = Digest::SHA->new(256)->addfile($files->child("Caravan-Test-Ns-1.tar.gz")->stringify, 'b')->hexdigest;

# a static http server: any path is answered with the file of its last component's name
my $server = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
my $port = $server->sockport;
my $pid = fork // die $!;
if (!$pid) {
    while (my $c = $server->accept) {
        my $req = <$c> // next;
        while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
        my ($path) = $req =~ m{^\w+ (\S+)};
        (my $name = $path) =~ s{.*/}{};
        my $f = $files->child($name);
        if ($name ne '' && -f $f) {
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

# team A's mirror, a path on a host that has others
$app->write_cpanfile("mirror 'http://127.0.0.1:$port/teamA/';\nrequires 'Caravan::Test::Ns';\n");
$app->run_ok("install");

my $dists = $state->child('cache/dists');
my @ours = grep { $_->basename eq 'Caravan-Test-Ns-1.tar.gz' } @{ $dists->visit(sub { push @{$_[1]{f}}, $_[0] }, { recurse => 1 })->{f} || [] };
is scalar(@ours), 1, "cached once" or diag explain \@ours;

# other archives at the same PAUSE path, in namespaces that sort before team A's
for my $ns ('127.0.0.1_' . $port, 'cpan', '0-teamB-0000000000') {
    my $f = $dists->child($ns, 'L/LO/LOCAL/Caravan-Test-Ns-1.tar.gz');
    $f->parent->mkpath;
    $f->spew_raw("not team A's archive from $ns\n");
}

# an artifact from before caravan recorded its archive's hash: the lock takes it from the cache
my ($json) = grep { $_->slurp =~ /Caravan-Test-Ns/ } @{ $state->visit(sub { push @{$_[1]{f}}, $_[0] if $_[0]->basename eq 'install.json' }, { recurse => 1 })->{f} || [] };
ok $json, "the artifact's install.json";
my $meta = decode_json($json->slurp);
delete $meta->{sha256};
$json->spew(encode_json($meta));
$app->dir->child('cpanfile.snapshot.sha256')->remove;
$app->run_ok("install");
like $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr/^\Q$real\E  L\/LO\/LOCAL\/Caravan-Test-Ns-1\.tar\.gz$/m, "locked with team A's archive's hash";

# no hash in the lock: vendor/cache gets team A's archive
$app->dir->child('cpanfile.snapshot.sha256')->remove;
$app->run_ok("package");
my $vendored = $app->dir->child('vendor/cache/authors/id/L/LO/LOCAL/Caravan-Test-Ns-1.tar.gz');
is(Digest::SHA->new(256)->addfile($vendored->stringify, "b")->hexdigest, $real, "caravan package copies team A's archive");

done_testing;
